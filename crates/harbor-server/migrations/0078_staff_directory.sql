-- Staff who sign in with the company directory only: everyone, or whoever holds a role that asks for it.

ALTER TABLE platform.sign_in_setting
  ADD COLUMN directory_only  boolean NOT NULL DEFAULT false,
  -- the one administrator who still comes in with a password when the directory does not work
  ADD COLUMN emergency_id    uuid REFERENCES platform.staff_user (id),
  ADD COLUMN rule_version    int NOT NULL DEFAULT 1,
  ADD CONSTRAINT sign_in_setting_emergency CHECK (NOT directory_only OR emergency_id IS NOT NULL);

-- counts only in a session that came through a directory
ALTER TABLE platform.role ADD COLUMN needs_directory boolean NOT NULL DEFAULT false;

-- the emergency administrator came in with a password, and can do only what repairs the sign-in
ALTER TABLE platform.staff_session ADD COLUMN emergency boolean NOT NULL DEFAULT false;

-- Shown to every administrator until they have read it.
CREATE TABLE platform.emergency_use (
  id             uuid PRIMARY KEY,
  what           text NOT NULL CHECK (what IN ('signed_in', 'second_step_reset', 'rule_off')),
  -- whose emergency account it was
  staff_user_id  uuid NOT NULL REFERENCES platform.staff_user (id),
  -- who did it
  by_id          uuid NOT NULL REFERENCES platform.staff_user (id),
  by_name        text NOT NULL,
  at             timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX emergency_use_at ON platform.emergency_use (at);
ALTER TABLE platform.staff_user ADD COLUMN emergency_read_at timestamptz;

-- since when a directory does not answer, and the last time it was looked at
ALTER TABLE platform.sign_in_provider ADD COLUMN silent_since timestamptz;
ALTER TABLE platform.sign_in_provider ADD COLUMN looked uuid;
ALTER TABLE platform.sign_in_provider ADD COLUMN looked_at timestamptz;

-- Whether only an emergency administrator could still run Harbor without the directory.
CREATE FUNCTION platform.needs_emergency() RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM platform.sign_in_setting WHERE directory_only) OR EXISTS (SELECT 1 FROM platform.role WHERE everything AND needs_directory)
$$;

CREATE FUNCTION platform.keep_a_way_back() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  -- The lock of keep_an_administrator, so two changes cannot each count on what the other takes away.
  PERFORM pg_advisory_xact_lock(4611001);
  IF platform.needs_emergency()
    AND NOT EXISTS (SELECT 1 FROM platform.sign_in_setting s JOIN platform.administrator a ON a.id = s.emergency_id) THEN
    RAISE EXCEPTION 'the emergency administrator cannot be removed' USING ERRCODE = 'HB002';
  END IF;
  IF (EXISTS (SELECT 1 FROM platform.sign_in_setting WHERE directory_only) OR EXISTS (SELECT 1 FROM platform.role WHERE needs_directory))
    AND NOT EXISTS (SELECT 1 FROM platform.sign_in_provider WHERE on_at IS NOT NULL) THEN
    RAISE EXCEPTION 'the last directory cannot be switched off' USING ERRCODE = 'HB003';
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER sign_in_setting_way_back AFTER UPDATE OF directory_only, emergency_id ON platform.sign_in_setting
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION platform.keep_a_way_back();
CREATE CONSTRAINT TRIGGER role_way_back AFTER INSERT OR UPDATE OF needs_directory, everything ON platform.role
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION platform.keep_a_way_back();
CREATE CONSTRAINT TRIGGER role_grant_way_back AFTER UPDATE OR DELETE ON platform.role_grant
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION platform.keep_a_way_back();
CREATE CONSTRAINT TRIGGER staff_user_way_back AFTER UPDATE OF disabled_at ON platform.staff_user
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.disabled_at IS NOT NULL) EXECUTE FUNCTION platform.keep_a_way_back();
CREATE CONSTRAINT TRIGGER sign_in_provider_way_back AFTER UPDATE OF on_at ON platform.sign_in_provider
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.on_at IS NULL) EXECUTE FUNCTION platform.keep_a_way_back();
