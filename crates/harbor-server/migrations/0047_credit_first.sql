-- A balance whose club cannot be told holds its payer until a person has confirmed that Harbor charges here. Before
-- that it is asked about, whichever club it may be for. harbor_began also says yes where nobody ever said who charges,
-- and there it counts only when Harbor has something to charge.
CREATE OR REPLACE FUNCTION platform.credit_waits(club uuid, person uuid, company uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM platform.balance_waits w WHERE w.open AND (w.person_id = $2 OR w.company_id = $3) AND (w.amount_minor < 0 OR w.amount_minor IS NULL)
    AND (w.club_id = $1 OR w.club_id IS NULL AND NOT (platform.harbor_began($1, $2) AND (platform.runner($1, 'payments', $2) IS NOT NULL OR billing.charged_here($1)))))
$$;

-- Nobody is charged while credit of theirs has not come in. Whoever pays in person is not charged by a system, and a
-- payment that was taken is only written down.
CREATE OR REPLACE FUNCTION platform.guard_charge() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE payer record; r jsonb := to_jsonb(NEW);
BEGIN
  IF TG_TABLE_NAME = 'invoice' AND (r ->> 'kind' <> 'invoice' OR r ->> 'period_start' IS NULL AND r ->> 'run_id' IS NULL)
    OR TG_TABLE_NAME = 'payment' AND (r ->> 'how' NOT IN ('card', 'bank') OR r ->> 'cause' IN ('desk', 'history') OR r ->> 'cause' = 'link' AND r ->> 'state' = 'paid') THEN
    RETURN NEW;
  END IF;
  IF TG_TABLE_NAME = 'invoice' AND platform.import_open(NEW.club_id) THEN
    RAISE EXCEPTION 'an import into this club is not finished' USING ERRCODE = 'HB015';
  END IF;
  PERFORM platform.steady();
  SELECT person_id, company_id INTO payer FROM billing.account WHERE id = NEW.account_id;
  IF platform.credit_waits(NEW.club_id, payer.person_id, payer.company_id) THEN
    RAISE EXCEPTION 'credit of this payer did not come in' USING ERRCODE = 'HB027';
  END IF;
  IF NOT platform.may_charge(NEW.club_id, payer.person_id) THEN
    RAISE EXCEPTION 'this payer may still be billed by the current system' USING ERRCODE = 'HB014';
  END IF;
  RETURN NEW;
END $$;
