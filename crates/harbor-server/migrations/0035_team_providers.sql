-- The database of a team on a server with many takes no payment provider but the pretend one. The program
-- refuses the others as well, and this holds if it is ever mistaken. In every other database it does nothing.
-- The name is the one that begin_database in hosted/teams/keeper.rs gives. If it changes there, it changes here too.
CREATE FUNCTION billing.is_of_a_team() RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT current_database() ~ '^harbor_team_[0-9a-f]{16}$'
$$;

UPDATE billing.provider_account SET state = 'off', version = version + 1, updated_at = now()
  WHERE billing.is_of_a_team() AND provider <> 'demo' AND state = 'on';

CREATE FUNCTION billing.closed_to_teams() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  -- One that is there can be switched off, and nothing else about it changes.
  IF billing.is_of_a_team() AND NOT (TG_OP = 'UPDATE' AND NEW.state = 'off'
    AND (NEW.id, NEW.club_id, NEW.provider, NEW.key_name, NEW.settings) IS NOT DISTINCT FROM (OLD.id, OLD.club_id, OLD.provider, OLD.key_name, OLD.settings)) THEN
    RAISE EXCEPTION 'no payment provider can be used by a team yet';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER closed_to_teams BEFORE INSERT OR UPDATE ON billing.provider_account
  FOR EACH ROW WHEN (NEW.provider <> 'demo') EXECUTE FUNCTION billing.closed_to_teams();
