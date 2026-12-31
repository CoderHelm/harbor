-- What a program costs, and what was agreed when somebody got a place in it.

-- 'outside': Harbor asks for no money, as before this step. 'here': whoever gets a place gets a bill, or a price of zero.
ALTER TABLE bookings.offering ADD COLUMN money text NOT NULL DEFAULT 'outside' CONSTRAINT offering_money CHECK (money IN ('here', 'outside'));

-- A price is never edited. It ends, and another one begins. Only a price for the whole program and for everybody is sold so
-- far. The other kinds have their columns already, so that a later release can add them and this one does not take them for its own.
CREATE TABLE billing.price (
  id            uuid PRIMARY KEY,
  offering_id   uuid REFERENCES bookings.offering (id),
  covers        text NOT NULL DEFAULT 'whole' CONSTRAINT price_covers CHECK (covers IN ('whole', 'part', 'parts', 'all')),
  part_id       uuid REFERENCES bookings.offering_part (id),
  parts         int CHECK (parts > 1),
  name          text CHECK (name <> ''),
  -- as the club writes its prices, with or without tax. Zero is free, and somebody said so
  amount_minor  bigint NOT NULL CHECK (amount_minor >= 0),
  sold_from     date,
  sold_to       date CHECK (sold_to >= sold_from),
  for_whom      text NOT NULL DEFAULT 'everyone' CONSTRAINT price_for_whom CHECK (for_whom IN ('everyone', 'members', 'plans')),
  plan_ids      uuid[] NOT NULL DEFAULT '{}',
  desk_only     boolean NOT NULL DEFAULT false,
  -- the club's usual tax, and the account for programs, when left empty
  tax_category  text,
  ledger_code   text REFERENCES billing.ledger_account (code),
  actor         jsonb NOT NULL,
  created_at    timestamptz NOT NULL DEFAULT now(),
  ended_at      timestamptz,
  ended_by      jsonb,
  -- what it is the price of: exactly one. A later step adds its column here
  CONSTRAINT price_of_one CHECK (num_nonnulls(offering_id) = 1),
  CONSTRAINT price_covers_what CHECK ((covers = 'part') = (part_id IS NOT NULL) AND (covers = 'parts') = (parts IS NOT NULL)),
  CONSTRAINT price_ended CHECK ((ended_at IS NULL) = (ended_by IS NULL)),
  CONSTRAINT price_one_at_a_time EXCLUDE USING gist (offering_id WITH =, daterange(sold_from, sold_to, '[]') WITH &&)
    WHERE (ended_at IS NULL AND covers = 'whole' AND for_whom = 'everyone' AND NOT desk_only)
);
CREATE INDEX price_offering ON billing.price (offering_id);

CREATE FUNCTION billing.price_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
    AND to_jsonb(NEW) - '{ended_at,ended_by}'::text[] = to_jsonb(OLD) - '{ended_at,ended_by}'::text[] THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'a price is never edited, it ends';
END $$;
CREATE TRIGGER price_kept BEFORE UPDATE OR DELETE ON billing.price FOR EACH ROW EXECUTE FUNCTION billing.price_kept();
CREATE TRIGGER price_not_emptied BEFORE TRUNCATE ON billing.price FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

INSERT INTO billing.ledger_account VALUES ('program_income', 'Program income', 'income') ON CONFLICT DO NOTHING;

-- One place that was sold or given, with everything that decided its price. No names, and of a card only its brand and last four.
CREATE TABLE billing.place (
  id            uuid PRIMARY KEY,
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  enrolment_id  uuid UNIQUE REFERENCES bookings.enrolment (id),
  -- who it is for. What is not an enrollment can be for nobody we know as a person, such as a school
  person_id     uuid REFERENCES people.person (id),
  account_id    uuid REFERENCES billing.account (id),
  -- billed: there is a bill. free: the price is zero. outside: paid outside Harbor, as staff said
  how           text NOT NULL CONSTRAINT place_how CHECK (how IN ('billed', 'free', 'outside')),
  invoice_id    uuid REFERENCES billing.invoice (id),
  amount_minor  bigint NOT NULL CHECK (amount_minor >= 0),
  tax_minor     bigint NOT NULL CHECK (tax_minor >= 0),
  total_minor   bigint NOT NULL CHECK (total_minor >= 0),
  currency      char(3) NOT NULL,
  tax_included  boolean NOT NULL,
  tax_category  text NOT NULL,
  ledger_code   text NOT NULL REFERENCES billing.ledger_account (code),
  -- the price and its parts, by id and amount
  why           jsonb NOT NULL,
  reason        text,
  first_on      date NOT NULL,
  last_on       date NOT NULL,
  -- what the payer agreed to in words, when they are charged automatically
  agreed        jsonb,
  actor         jsonb NOT NULL,
  sold_at       timestamptz NOT NULL DEFAULT now(),
  -- what was sold: exactly one. A later step adds its column here
  CONSTRAINT place_of_one CHECK (num_nonnulls(enrolment_id) = 1),
  CONSTRAINT place_enrolled_person CHECK (enrolment_id IS NULL OR person_id IS NOT NULL),
  CONSTRAINT place_billed CHECK ((how = 'billed') = (invoice_id IS NOT NULL)),
  CONSTRAINT place_days CHECK (first_on <= last_on),
  CONSTRAINT place_sums CHECK (how = 'billed' AND account_id IS NOT NULL AND total_minor > 0 OR how <> 'billed' AND total_minor = 0)
);
CREATE INDEX place_person ON billing.place (person_id);
CREATE INDEX place_account ON billing.place (account_id) WHERE account_id IS NOT NULL;
CREATE INDEX place_invoice ON billing.place (invoice_id) WHERE invoice_id IS NOT NULL;

-- Whose it is changes when two records become one. What staff typed can be taken away when somebody is erased.
CREATE FUNCTION billing.place_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND (NEW.reason IS NULL OR NEW.reason = OLD.reason)
    AND to_jsonb(NEW) - '{account_id,person_id,reason}'::text[] = to_jsonb(OLD) - '{account_id,person_id,reason}'::text[] THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'what was sold stays as it was sold';
END $$;
CREATE TRIGGER place_kept BEFORE UPDATE OR DELETE ON billing.place FOR EACH ROW EXECUTE FUNCTION billing.place_kept();
CREATE TRIGGER place_not_emptied BEFORE TRUNCATE ON billing.place FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- A billed place that ended while its bill still stands. Until somebody decides what happens to the money, nothing on that
-- bill is charged by itself.
CREATE TABLE billing.place_end (
  place_id    uuid PRIMARY KEY REFERENCES billing.place (id),
  invoice_id  uuid NOT NULL REFERENCES billing.invoice (id),
  ended_at    timestamptz NOT NULL DEFAULT now(),
  -- kept: the bill stays as it is. taken_off: an amount came off it. changed: both, in a later release
  decided     text CONSTRAINT place_end_decided CHECK (decided IN ('kept', 'taken_off', 'changed')),
  decided_at  timestamptz,
  decided_by  jsonb,
  CONSTRAINT place_end_decided_by CHECK ((decided IS NULL) = (decided_at IS NULL) AND (decided IS NULL) = (decided_by IS NULL))
);
CREATE INDEX place_end_waits ON billing.place_end (invoice_id) WHERE decided_at IS NULL;

CREATE FUNCTION billing.place_end_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND OLD.decided_at IS NULL AND NEW.decided_at IS NOT NULL
    AND (NEW.place_id, NEW.invoice_id, NEW.ended_at) = (OLD.place_id, OLD.invoice_id, OLD.ended_at) THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'this was decided already';
END $$;
CREATE TRIGGER place_end_kept BEFORE UPDATE OR DELETE ON billing.place_end FOR EACH ROW EXECUTE FUNCTION billing.place_end_kept();
CREATE TRIGGER place_end_not_emptied BEFORE TRUNCATE ON billing.place_end FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();

-- However a place ends, also by the release before this one: the enrollment is what says so.
CREATE FUNCTION billing.place_ends() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.place_end (place_id, invoice_id) SELECT p.id, p.invoice_id FROM billing.place p JOIN billing.invoice_standing i ON i.id = p.invoice_id
    WHERE p.enrolment_id = NEW.id AND i.total_minor > i.credited_minor ON CONFLICT DO NOTHING;
  RETURN NULL;
END $$;
CREATE TRIGGER place_ends AFTER UPDATE OF state ON bookings.enrolment FOR EACH ROW WHEN (NEW.state = 'cancelled' AND OLD.state <> 'cancelled')
  EXECUTE FUNCTION billing.place_ends();

CREATE FUNCTION billing.place_waits(bill uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.place_end e WHERE e.invoice_id = bill AND e.decided_at IS NULL)
$$;

-- As before, and nothing of a bill is late while the money for a place on it is undecided. The plans, the steps of a debt, the
-- reminders and the door all ask here.
CREATE OR REPLACE FUNCTION billing.late(invoice uuid, before date) RETURNS bigint LANGUAGE plpgsql STABLE AS $$
BEGIN
  IF billing.place_waits(invoice) THEN
    RETURN 0;
  END IF;
  RETURN (SELECT CASE WHEN p.id IS NULL THEN CASE WHEN i.due_on < before THEN i.open_minor ELSE 0 END
      ELSE greatest(0, (SELECT coalesce(sum(t.amount_minor), 0) FROM billing.installment t WHERE t.plan_id = p.id AND t.due_on < before) - (p.total_minor - i.open_minor))::bigint END
    FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id WHERE i.id = invoice);
END $$;

-- Whether a charge that nobody pressed for would take money for such a bill: it names the bill, or it names none and asks for
-- more than is late without it.
CREATE FUNCTION billing.charge_waits(payer uuid, bill uuid, cause text, amount bigint) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  IF billing.by_a_person(cause) THEN
    RETURN false;
  END IF;
  IF bill IS NOT NULL THEN
    RETURN billing.place_waits(bill);
  END IF;
  RETURN EXISTS (SELECT 1 FROM billing.place_end e JOIN billing.invoice i ON i.id = e.invoice_id WHERE e.decided_at IS NULL AND i.account_id = payer)
    AND amount > billing.overdue(payer, (SELECT billing.today(a.club_id) + 1 FROM billing.account a WHERE a.id = payer));
END $$;

-- The last word when a charge is saved. It only ever refuses more than the guards that are there.
CREATE FUNCTION billing.no_charge_while_undecided() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF billing.charge_waits(NEW.account_id, NEW.invoice_id, NEW.cause, NEW.amount_minor) THEN
    RAISE EXCEPTION 'a place on this bill ended, and what happens to its money is not decided' USING ERRCODE = 'HB041';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER no_charge_while_undecided BEFORE INSERT ON billing.payment FOR EACH ROW WHEN (NEW.how IN ('card', 'bank'))
  EXECUTE FUNCTION billing.no_charge_while_undecided();

-- Nobody gets a place in a program with a price unless it was sold or given. The release before this one knows no prices, so its
-- change is refused as a whole instead of giving a place away.
CREATE FUNCTION billing.place_was_sold() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM bookings.offering o JOIN bookings.enrolment e ON e.offering_id = o.id WHERE e.id = NEW.id AND e.state = 'enrolled' AND o.money = 'here')
    AND NOT EXISTS (SELECT 1 FROM billing.place WHERE enrolment_id = NEW.id) THEN
    RAISE EXCEPTION 'this program has a price, and enrollment % was not sold', NEW.id USING ERRCODE = 'HB042';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER place_was_sold AFTER INSERT ON bookings.enrolment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.state = 'enrolled')
  EXECUTE FUNCTION billing.place_was_sold();
CREATE CONSTRAINT TRIGGER place_was_sold_later AFTER UPDATE OF state ON bookings.enrolment DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
  WHEN (NEW.state = 'enrolled' AND OLD.state <> 'enrolled') EXECUTE FUNCTION billing.place_was_sold();

ANALYZE bookings.offering (money);
