-- Every rule about whom Harbor may charge, and one more: what was asked for before a restore can always be written down,
-- also for a payer whom Harbor did not charge at that earlier time.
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
  -- What was asked for before the database was restored to an earlier time is only written down. It is never sent.
  IF TG_TABLE_NAME = 'payment' AND r ->> 'state' = 'unknown' AND EXISTS (SELECT 1 FROM billing.put_back_ask WHERE id = NEW.id) THEN
    RETURN NEW;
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
