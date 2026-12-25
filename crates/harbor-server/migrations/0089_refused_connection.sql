-- When a provider turns the club down, such as for its key, that says nothing about a payer. Nothing more is charged through
-- the account until a person says that it works again, and whoever was asked for meanwhile stands as if nobody had asked.

CREATE TABLE billing.provider_refusal (
  id                  uuid PRIMARY KEY,
  provider_account_id uuid NOT NULL REFERENCES billing.provider_account (id),
  -- in the words of the provider
  said                text NOT NULL,
  began_at            timestamptz NOT NULL DEFAULT now(),
  ended_at            timestamptz,
  ended_by            jsonb,
  CHECK ((ended_at IS NULL) = (ended_by IS NULL))
);
CREATE UNIQUE INDEX provider_refusal_open ON billing.provider_refusal (provider_account_id) WHERE ended_at IS NULL;
CREATE INDEX provider_refusal_account ON billing.provider_refusal (provider_account_id, ended_at);

-- Charges that the provider refused to look at, and that count as never tried.
CREATE TABLE billing.untried (
  payment_id  uuid PRIMARY KEY REFERENCES billing.payment (id),
  run_item_id uuid REFERENCES billing.run_item (id),
  -- whether it was refused for the `club`, or `alike` with others in a row
  why         text NOT NULL CHECK (why IN ('club', 'alike')),
  at          timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX untried_item ON billing.untried (run_item_id) WHERE run_item_id IS NOT NULL;

-- Set while the refusal of the club is the only thing that stopped a run.
ALTER TABLE billing.run ADD COLUMN refused boolean NOT NULL DEFAULT false;

-- refused: the provider would not take the question to the bank, and it is not known to lie with the club. It is no answer of a
-- bank, so it does not count towards the tries of a card.
ALTER TABLE billing.payment_failure DROP CONSTRAINT payment_failure_kind_check;
ALTER TABLE billing.payment_failure ADD CONSTRAINT payment_failure_kind_check
  CHECK (kind IN ('declined', 'returned', 'inquiry', 'fraud_report', 'incoming', 'dispute', 'news', 'refused'));
-- when staff were last told that nobody has looked at it
ALTER TABLE billing.payment_failure ADD COLUMN reminded_at timestamptz;

-- Whether a person has to say first what a refusal means for a payer, or news about a payment that was refused. No debt begins by
-- itself until then.
CREATE FUNCTION billing.is_unclear(payer uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.payment_failure f JOIN billing.payment_method m ON m.id = f.method_id AND m.ended_at IS NULL JOIN billing.payment p ON p.id = f.payment_id
    WHERE f.account_id = payer AND (f.kind = 'refused' OR (f.kind = 'news' AND p.state = 'missed')) AND f.next = 'person' AND f.lifted_at IS NULL)
$$;

-- What waits for a person at one club stops the card at the others too, but not when the provider refused to ask the bank.
-- That says nothing about the card, so each club finds out by itself.
CREATE OR REPLACE FUNCTION billing.waits_for_person(payer uuid, method uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN billing.waits_here(payer, method)
    OR EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.method_id = ANY (billing.same_card(method)) AND f.next = 'person' AND f.code <> 'let_go' AND f.kind <> 'refused' AND f.lifted_at IS NULL);
END $$;
CREATE OR REPLACE FUNCTION billing.overtaken(payer uuid, method uuid, asked_for text, actor jsonb, asked_at timestamptz) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
BEGIN
  IF method IS NULL OR NOT billing.waits_for_person(payer, method) THEN
    RETURN false;
  END IF;
  RETURN NOT coalesce(billing.by_a_person(asked_for) AND actor ->> 'kind' = 'staff' AND asked_at > (
    SELECT max(coalesce(f.waits_since, 'infinity')) FROM billing.payment_failure f
    WHERE f.next = 'person' AND f.lifted_at IS NULL AND (f.method_id = method OR (f.account_id = payer AND f.code = 'let_go')
      OR (f.method_id = ANY (billing.same_card(method)) AND f.code <> 'let_go' AND f.kind <> 'refused'))), false);
END $$;

-- Whether the provider refuses the account that a payer would be charged through.
CREATE FUNCTION billing.is_refused(payer uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (
    SELECT 1 FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id AND o.state = 'on'
      JOIN billing.account a ON a.club_id = o.club_id AND a.collect = 'charge'
      JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL AND m.provider = o.provider AND m.kind = ANY (o.kinds)
    WHERE r.ended_at IS NULL AND a.id = payer)
$$;

-- The day before which a bill had to be due to be `days` late. Days on which the provider refused the club do not count.
CREATE FUNCTION billing.late_since(payer uuid, today date, days int) RETURNS date LANGUAGE plpgsql STABLE AS $$
DECLARE stood daterange[]; day date := today; left_over int := days;
BEGIN
  SELECT array_agg(daterange(platform.local(r.began_at, c.zone_moments, c.zone_offsets)::date, platform.local(r.ended_at, c.zone_moments, c.zone_offsets)::date)) INTO stood
    FROM billing.provider_refusal r JOIN billing.provider_account o ON o.id = r.provider_account_id
      JOIN billing.account a ON a.club_id = o.club_id AND a.collect = 'charge' JOIN platform.club c ON c.id = a.club_id
      JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL AND m.provider = o.provider AND m.kind = ANY (o.kinds)
    WHERE a.id = payer;
  IF stood IS NULL THEN
    RETURN today - days;
  END IF;
  WHILE left_over > 0 LOOP
    IF NOT day <@ ANY (stood) THEN
      left_over := left_over - 1;
    END IF;
    day := day - 1;
  END LOOP;
  RETURN day;
END $$;

-- Undoes a charge that the provider refused to look at. The payer gets back the day's one try and the step of a debt that asked
-- for it, and their bill is charged again: by its run, or by the regular work when the run is done.
CREATE FUNCTION billing.undo_try(payment uuid, why text) RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public AS $$
DECLARE item uuid;
BEGIN
  DELETE FROM billing.debt_step_done d USING billing.debt_step_done x
    WHERE x.payment_id = payment AND d.case_id = x.case_id AND d.action = 'retry' AND d.done_on = x.done_on;
  INSERT INTO billing.untried (payment_id, run_item_id, why)
    SELECT p.id, p.run_item_id, undo_try.why FROM billing.payment p WHERE p.id = payment AND p.state = 'missed' AND p.provider_ref IS NULL
    RETURNING run_item_id INTO item;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'only a charge that never reached the bank can be undone';
  END IF;
  UPDATE billing.payment_failure f SET lifted_at = now(), lifted_by = '{"kind": "harbor", "name": "Harbor"}' WHERE f.payment_id = payment AND f.lifted_at IS NULL;
  UPDATE billing.payment p SET tried_on = NULL, run_item_id = NULL, look = NULL, version = p.version + 1 WHERE p.id = payment;
  UPDATE billing.run_item i SET state = CASE WHEN r.state = 'done' THEN 'declined' ELSE 'invoiced' END, held_back = r.state = 'done',
      note = CASE WHEN r.state = 'done' THEN 'The payment provider does not accept this club''s key, so this one waits until it does.' END, updated_at = now()
    FROM billing.run r WHERE i.id = item AND r.id = i.run_id;
END $$;
REVOKE ALL ON FUNCTION billing.undo_try FROM PUBLIC;

-- The same as before, without the charges that count as never tried.
CREATE OR REPLACE FUNCTION billing.last_try(payer uuid) RETURNS TABLE (state text, text text, created_at timestamptz) LANGUAGE sql STABLE AS $$
  SELECT CASE WHEN b.reason IS NULL THEN p.state ELSE 'returned' END, coalesce(nullif(b.reason, ''), p.decline_text), p.created_at FROM billing.payment p
    LEFT JOIN LATERAL (SELECT coalesce(x.reason, '') AS reason FROM billing.dispute x WHERE x.payment_id = p.id AND x.state = 'lost' ORDER BY x.id DESC LIMIT 1) b ON true
  WHERE p.account_id = payer AND p.how IN ('card', 'bank') AND p.cause <> 'history' AND NOT EXISTS (SELECT 1 FROM billing.untried k WHERE k.payment_id = p.id)
  ORDER BY p.id DESC LIMIT 1
$$;

-- The list of who owes says whether the last charge was declined, so such a charge is taken out of it here as well.
CREATE FUNCTION billing.owing_came_untried() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM billing.keep_owing(ARRAY(SELECT DISTINCT p.account_id FROM came k JOIN billing.payment p ON p.id = k.payment_id JOIN billing.debt_case d ON d.account_id = p.account_id AND d.state = 'open'));
  RETURN NULL;
END $$;
CREATE TRIGGER owing_came AFTER INSERT ON billing.untried REFERENCING NEW TABLE AS came FOR EACH STATEMENT EXECUTE FUNCTION billing.owing_came_untried();
