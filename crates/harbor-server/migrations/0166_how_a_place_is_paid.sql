-- How a place is paid outside Harbor has a text of its own. The reason only ever says why staff let somebody in although a rule was against it.
ALTER TABLE billing.place ADD COLUMN paid_how text CONSTRAINT place_paid_how CHECK (paid_how IS NULL OR how = 'outside' AND paid_how <> '');
COMMENT ON COLUMN billing.place.paid_how IS 'how it is paid outside Harbor, as staff wrote it';
COMMENT ON COLUMN billing.place.reason IS 'why staff let them in although a rule was against it';

-- As before, and what staff typed there can be taken away as well when somebody is erased.
CREATE OR REPLACE FUNCTION billing.place_kept() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND (NEW.reason IS NULL OR NEW.reason = OLD.reason) AND (NEW.paid_how IS NULL OR NEW.paid_how = OLD.paid_how)
    AND to_jsonb(NEW) - '{account_id,person_id,reason,paid_how}'::text[] = to_jsonb(OLD) - '{account_id,person_id,reason,paid_how}'::text[] THEN
    RETURN NEW;
  END IF;
  RAISE EXCEPTION 'what was sold stays as it was sold';
END $$;
