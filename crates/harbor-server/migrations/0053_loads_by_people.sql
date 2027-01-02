-- What a program sends changes what somebody pays only when a person looked at it.

ALTER TABLE platform.import_batch
  -- Stands for the files as they were checked. A load of other bytes is refused.
  ADD COLUMN files_sum text,
  -- The person who loads it. Empty when a program does.
  ADD COLUMN allowed_by jsonb;

-- A key sells nothing, so an old one is not shown as if it could.
UPDATE platform.api_key SET permissions = array_remove(permissions, 'memberships.sell') WHERE 'memberships.sell' = ANY(permissions);

-- A day that was billed stays billed where Harbor may charge, whatever program writes it. While another system
-- charges, that system may correct its own days.
CREATE FUNCTION memberships.keep_billed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF EXISTS (SELECT 1 FROM billing.account a WHERE a.id = OLD.account_id AND platform.may_charge(OLD.club_id, a.person_id)
      OR a.id = NEW.account_id AND platform.may_charge(NEW.club_id, a.person_id)) THEN
    RAISE EXCEPTION 'membership % is billed up to %', OLD.id, OLD.billed_through USING ERRCODE = 'check_violation', CONSTRAINT = 'billed_days_stay';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER keep_billed BEFORE UPDATE OF billed_through ON memberships.membership FOR EACH ROW
  WHEN (OLD.billed_through IS NOT NULL AND (NEW.billed_through IS NULL OR NEW.billed_through < OLD.billed_through))
  EXECUTE FUNCTION memberships.keep_billed();
