-- One answer to where the income of a product goes and how it is taxed, from lists and by code.

-- The tax categories of the whole organization. A club says which of its own rates stand behind one.
CREATE TABLE billing.tax_kind (
  code        text PRIMARY KEY CHECK (code ~ '^[a-z][a-z0-9_]{0,39}$'),
  name        text NOT NULL CHECK (name <> ''),
  created_at  timestamptz NOT NULL DEFAULT now()
);
INSERT INTO billing.tax_kind (code, name) VALUES ('none', 'No tax');
INSERT INTO billing.tax_kind (code, name)
  SELECT DISTINCT ON (code) code, name FROM (SELECT code, name, count(*) AS clubs FROM billing.tax_category GROUP BY code, name) x ORDER BY code, clubs DESC, name
  ON CONFLICT DO NOTHING;
-- A category that a club adds is on the list from then on, as its accounts are.
CREATE FUNCTION billing.tax_kind_is_listed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  INSERT INTO billing.tax_kind (code, name) VALUES (NEW.code, NEW.name) ON CONFLICT DO NOTHING;
  RETURN NEW;
END $$;
CREATE TRIGGER tax_kind_is_listed BEFORE INSERT ON billing.tax_category FOR EACH ROW EXECUTE FUNCTION billing.tax_kind_is_listed();
ALTER TABLE billing.tax_category ADD FOREIGN KEY (code) REFERENCES billing.tax_kind (code);

-- What a club set for a product that is no plan. For a plan it stands in billing.accounting_map.
CREATE TABLE billing.product_account (
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  product_id    uuid NOT NULL REFERENCES catalog.item (id),
  ledger_code   text NOT NULL REFERENCES billing.ledger_account (code),
  tax_category  text NOT NULL,
  version       int NOT NULL DEFAULT 1,
  PRIMARY KEY (club_id, product_id),
  FOREIGN KEY (club_id, tax_category) REFERENCES billing.tax_category (club_id, code)
);

-- Harbor gives each club a usual account and a usual tax. They count as chosen when somebody saved them.
ALTER TABLE billing.club_settings
  ADD COLUMN default_chosen_by jsonb,
  ADD COLUMN default_chosen_at timestamptz,
  ADD CHECK ((default_chosen_by IS NULL) = (default_chosen_at IS NULL));

-- How each product was booked by the last run that was started. Another answer is shown before a run and confirmed once.
CREATE TABLE billing.booked_as (
  club_id       uuid NOT NULL REFERENCES platform.club (id),
  product_id    uuid NOT NULL REFERENCES catalog.item (id),
  ledger_code   text NOT NULL REFERENCES billing.ledger_account (code),
  tax_category  text NOT NULL REFERENCES billing.tax_kind (code),
  updated_at    timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (club_id, product_id)
);
INSERT INTO billing.booked_as (club_id, product_id, ledger_code, tax_category)
  SELECT s.club_id, p.id, coalesce(m.ledger_code, s.default_ledger_code), coalesce(m.tax_category, s.default_tax)
  FROM billing.club_settings s CROSS JOIN catalog.plan p LEFT JOIN billing.accounting_map m ON m.club_id = s.club_id AND m.plan_id = p.id
  WHERE EXISTS (SELECT 1 FROM billing.invoice_line l JOIN billing.invoice i ON i.id = l.invoice_id WHERE i.club_id = s.club_id AND l.plan_id = p.id);

-- How a run books each product in it: settled when it is worked out, and the same when it bills.
CREATE TABLE billing.run_booking (
  run_id            uuid NOT NULL REFERENCES billing.run (id),
  product_id        uuid NOT NULL REFERENCES catalog.item (id),
  ledger_code       text NOT NULL REFERENCES billing.ledger_account (code),
  tax_category      text NOT NULL REFERENCES billing.tax_kind (code),
  was_ledger_code   text REFERENCES billing.ledger_account (code),
  was_tax_category  text REFERENCES billing.tax_kind (code),
  tax_minor         bigint NOT NULL DEFAULT 0,
  -- the tax on the same bills if it were booked as before
  was_tax_minor     bigint NOT NULL DEFAULT 0,
  -- what the payers pay more than that, all together. Nothing where prices include tax
  more_minor        bigint NOT NULL DEFAULT 0,
  PRIMARY KEY (run_id, product_id),
  CHECK ((was_ledger_code IS NULL) = (was_tax_category IS NULL))
);
ALTER TABLE billing.run
  -- set when the rows above say how it books. The release before leaves it empty
  ADD COLUMN booked_at timestamptz,
  ADD COLUMN bookings_confirmed_by jsonb,
  ADD COLUMN bookings_confirmed_at timestamptz,
  ADD CHECK ((bookings_confirmed_by IS NULL) = (bookings_confirmed_at IS NULL));

-- A run that the release before worked out books its plans the way that release did, whoever bills it.
CREATE FUNCTION billing.book_as_before(run uuid, club uuid) RETURNS void LANGUAGE sql AS $$
  INSERT INTO billing.run_booking (run_id, product_id, ledger_code, tax_category)
    SELECT run, p.id, coalesce(m.ledger_code, s.default_ledger_code, 'income'), coalesce(m.tax_category, s.default_tax, 'none')
    FROM (SELECT DISTINCT m.plan_id AS id FROM billing.run_item i CROSS JOIN unnest(i.memberships) x(id) JOIN memberships.membership m ON m.id = x.id WHERE i.run_id = run) p
      LEFT JOIN billing.club_settings s ON s.club_id = club LEFT JOIN billing.accounting_map m ON m.club_id = club AND m.plan_id = p.id
    ON CONFLICT DO NOTHING
$$;
CREATE FUNCTION billing.run_is_booked() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.book_as_before(NEW.id, NEW.club_id);
  NEW.booked_at := now();
  RETURN NEW;
END $$;
CREATE TRIGGER run_is_booked BEFORE UPDATE OF state ON billing.run FOR EACH ROW
  WHEN (NEW.state = 'ready' AND NEW.booked_at IS NULL) EXECUTE FUNCTION billing.run_is_booked();
SELECT billing.book_as_before(id, club_id) FROM billing.run WHERE state IN ('ready', 'running', 'paused');
UPDATE billing.run SET booked_at = now() WHERE state IN ('ready', 'running', 'paused');

-- What a run was started with, or somebody confirmed, is what the next one is held against.
CREATE FUNCTION billing.keep_bookings(run uuid) RETURNS void LANGUAGE sql AS $$
  INSERT INTO billing.booked_as AS b (club_id, product_id, ledger_code, tax_category)
    SELECT r.club_id, x.product_id, x.ledger_code, x.tax_category FROM billing.run_booking x JOIN billing.run r ON r.id = x.run_id WHERE x.run_id = run
    ON CONFLICT (club_id, product_id) DO UPDATE SET ledger_code = EXCLUDED.ledger_code, tax_category = EXCLUDED.tax_category, updated_at = now()
    WHERE (b.ledger_code, b.tax_category) <> (EXCLUDED.ledger_code, EXCLUDED.tax_category)
$$;

-- A run in which a product is booked in another way than before starts only when somebody confirmed that.
CREATE FUNCTION billing.run_is_confirmed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.bookings_confirmed_at IS NULL AND EXISTS (SELECT 1 FROM billing.run_booking
      WHERE run_id = NEW.id AND was_ledger_code IS NOT NULL AND (ledger_code, tax_category) IS DISTINCT FROM (was_ledger_code, was_tax_category)) THEN
    RAISE EXCEPTION 'run % books products in another way and nobody confirmed it', NEW.id USING ERRCODE = 'check_violation', CONSTRAINT = 'run_is_confirmed';
  END IF;
  PERFORM billing.keep_bookings(NEW.id);
  RETURN NEW;
END $$;
CREATE TRIGGER run_is_confirmed BEFORE UPDATE OF state ON billing.run FOR EACH ROW
  WHEN (NEW.state = 'running' AND OLD.state = 'ready') EXECUTE FUNCTION billing.run_is_confirmed();

-- The account and the tax category of a product are chosen from the lists of the organization.
UPDATE catalog.kind SET definition = jsonb_set(definition, '{fields}', (
  SELECT jsonb_agg(CASE f ->> 'name'
    WHEN 'account' THEN f || '{"type": "choice", "options_from": "income_accounts", "help": "Accounts are added under Billing."}'
    WHEN 'tax' THEN f || '{"type": "choice", "options_from": "tax_categories", "help": "Each club has its own rates for it."}'
    ELSE f END ORDER BY n) FROM jsonb_array_elements(definition -> 'fields') WITH ORDINALITY x(f, n)))
  WHERE code = 'account_map';

-- What an item of the shop is sold as at a club, which says its account and tax. One without keeps the rate it had.
ALTER TABLE desk.item_club ADD COLUMN product_id uuid REFERENCES catalog.item (id);
-- A line from the shelf keeps the account it was sold with too. Without one it is desk_sales.
ALTER TABLE desk.sale_line DROP CONSTRAINT sale_line_income, ADD CONSTRAINT sale_line_income CHECK (product_id IS NULL OR income IS NOT NULL),
  -- the price was one with tax in it, at a club that writes prices so
  ADD COLUMN tax_included boolean NOT NULL DEFAULT false;
-- A return is worked out like its sale. A program that does not know how is refused.
CREATE FUNCTION desk.return_is_alike() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM desk.sale_line WHERE id = NEW.returns_line_id AND (tax_included, income) IS DISTINCT FROM (NEW.tax_included, NEW.income)) THEN
    RAISE EXCEPTION 'line % is returned in another way than it was sold', NEW.returns_line_id USING ERRCODE = 'check_violation', CONSTRAINT = 'return_is_alike';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER return_is_alike BEFORE INSERT ON desk.sale_line FOR EACH ROW WHEN (NEW.returns_line_id IS NOT NULL) EXECUTE FUNCTION desk.return_is_alike();

-- What fees for late cancels and no shows are sold as at a club. Without one the account and tax for fees count.
ALTER TABLE billing.club_settings ADD COLUMN fee_product_id uuid REFERENCES catalog.item (id);
