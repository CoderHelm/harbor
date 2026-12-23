-- On a server with many teams: which team an account at a payment provider belongs to. It stands in the main
-- database, so the same account is never used by two, and it stays when a team is deleted.
CREATE TABLE platform.provider_claim (
  id                   uuid PRIMARY KEY,
  provider             text NOT NULL CHECK (provider <> ''),
  live                 boolean NOT NULL,
  -- account, store, reader, and whatever else only one team may use
  kind                 text NOT NULL CHECK (kind <> ''),
  -- the provider's own name for it
  reference            text NOT NULL CHECK (reference <> ''),
  team_id              uuid NOT NULL,
  -- what it was first claimed for, in the database of the team
  provider_account_id  uuid NOT NULL,
  made_at              timestamptz NOT NULL DEFAULT now(),
  -- when a card reader was taken out of use, after which another team may have it
  released_at          timestamptz
);
CREATE UNIQUE INDEX provider_claim_one ON platform.provider_claim (provider, live, kind, reference) WHERE released_at IS NULL;
CREATE INDEX provider_claim_team ON platform.provider_claim (team_id);

-- In the database of a team: the account at the provider that the keys were found to belong to.
ALTER TABLE billing.provider_account ADD COLUMN claim jsonb;
CREATE FUNCTION billing.claimed_first() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  -- An insert that meets the account becomes an update of it, which is looked at on its own.
  IF billing.is_of_a_team() AND NEW.state = 'on' AND NEW.claim IS NULL
    AND (TG_OP = 'UPDATE' OR NOT EXISTS (SELECT 1 FROM billing.provider_account WHERE id = NEW.id AND claim IS NOT NULL)) THEN
    RAISE EXCEPTION 'a payment provider is switched on only after its keys were tried';
  END IF;
  RETURN NEW;
END $$;
-- Runs after closed_to_teams, which goes by the alphabet.
CREATE TRIGGER needs_a_claim BEFORE INSERT OR UPDATE ON billing.provider_account
  FOR EACH ROW WHEN (NEW.provider <> 'demo') EXECUTE FUNCTION billing.claimed_first();

-- Payments also wait for a person after a team was put back, and after a closed one was opened again.
ALTER TABLE billing.put_back DROP CONSTRAINT put_back_why_check;
ALTER TABLE billing.put_back ADD CONSTRAINT put_back_why_check CHECK (why IN ('older', 'elsewhere', 'restored', 'closed'));
