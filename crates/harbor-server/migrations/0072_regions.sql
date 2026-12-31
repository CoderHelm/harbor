-- Clubs in regions, and roles over a region.

CREATE TABLE platform.region (
  id          uuid PRIMARY KEY,
  name        text NOT NULL CHECK (name <> ''),
  -- the region this one lies in
  inside      uuid REFERENCES platform.region (id),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX region_name ON platform.region (lower(name));
CREATE INDEX region_inside ON platform.region (inside);

-- A club is in one region at most. Which one decides rights, so when an older copy of the clubs is put back this stays as it
-- is now. A club may then be missing, which is why no foreign key holds it.
CREATE TABLE platform.club_region (
  club_id    uuid PRIMARY KEY,
  region_id  uuid NOT NULL REFERENCES platform.region (id)
);
CREATE INDEX club_region_region ON platform.club_region (region_id);

-- Roles over a region. They have tables of their own, because no clubs on a role_grant means every club.
CREATE TABLE platform.role_over (
  staff_user_id  uuid NOT NULL REFERENCES platform.staff_user (id),
  role_id        uuid NOT NULL REFERENCES platform.role (id),
  region_id      uuid NOT NULL REFERENCES platform.region (id),
  created_at     timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (staff_user_id, role_id, region_id)
);
CREATE INDEX role_over_role ON platform.role_over (role_id);
CREATE INDEX role_over_region ON platform.role_over (region_id);

CREATE TABLE platform.group_over (
  id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id  uuid NOT NULL REFERENCES platform.sign_in_provider (id),
  group_value  text NOT NULL CHECK (group_value <> ''),
  label        text NOT NULL DEFAULT '',
  role_id      uuid NOT NULL REFERENCES platform.role (id),
  region_id    uuid NOT NULL REFERENCES platform.region (id),
  created_at   timestamptz NOT NULL DEFAULT now(),
  UNIQUE (provider_id, group_value, role_id, region_id)
);
CREATE INDEX group_over_role ON platform.group_over (role_id);
CREATE INDEX group_over_region ON platform.group_over (region_id);

-- Clubs under one name, for finding and for reports. No role can name one.
CREATE TABLE platform.club_set (
  id          uuid PRIMARY KEY,
  name        text NOT NULL CHECK (name <> ''),
  version     int NOT NULL DEFAULT 1,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX club_set_name ON platform.club_set (lower(name));
CREATE TABLE platform.club_in_set (
  set_id   uuid NOT NULL REFERENCES platform.club_set (id) ON DELETE CASCADE,
  club_id  uuid NOT NULL REFERENCES platform.club (id) ON DELETE CASCADE,
  PRIMARY KEY (set_id, club_id)
);
CREATE INDEX club_in_set_club ON platform.club_in_set (club_id);

CREATE FUNCTION platform.region_in_order() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE deepest int;
BEGIN
  PERFORM pg_advisory_xact_lock(4611002);
  WITH RECURSIVE below(id, path) AS (
    SELECT id, ARRAY[id] FROM platform.region
    UNION ALL
    SELECT r.id, b.path || r.id FROM platform.region r JOIN below b ON r.inside = b.id WHERE cardinality(b.path) < 5)
  SELECT max(cardinality(path)) INTO deepest FROM below;
  IF deepest > 4 THEN
    RAISE EXCEPTION 'regions lie at most four deep and never in a circle' USING ERRCODE = 'check_violation', CONSTRAINT = 'region_depth';
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER region_in_order AFTER INSERT OR UPDATE OF inside ON platform.region
  FOR EACH ROW WHEN (NEW.inside IS NOT NULL) EXECUTE FUNCTION platform.region_in_order();

CREATE FUNCTION platform.club_is_there() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM platform.club WHERE id = NEW.club_id) THEN
    RAISE EXCEPTION 'only clubs that exist' USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER club_is_there BEFORE INSERT OR UPDATE ON platform.club_region FOR EACH ROW EXECUTE FUNCTION platform.club_is_there();

CREATE FUNCTION platform.club_left() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  DELETE FROM platform.club_region WHERE club_id = OLD.id;
  RETURN NULL;
END $$;
CREATE TRIGGER club_left AFTER DELETE ON platform.club FOR EACH ROW EXECUTE FUNCTION platform.club_left();

-- The clubs of a region and of those inside it. Never null, which would be every club.
CREATE FUNCTION platform.region_clubs(uuid) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  WITH RECURSIVE part(id) AS (
    SELECT r.id FROM platform.region r WHERE r.id = $1
    UNION
    SELECT r.id FROM platform.region r JOIN part ON r.inside = part.id)
  SELECT ARRAY(SELECT c.id FROM part JOIN platform.club_region x ON x.region_id = part.id JOIN platform.club c ON c.id = x.club_id ORDER BY c.id)
$$;

-- The same for any of several regions.
CREATE FUNCTION platform.clubs_in(regions uuid[]) RETURNS uuid[] LANGUAGE sql STABLE AS $$
  SELECT ARRAY(SELECT DISTINCT c FROM unnest(regions) r, unnest(platform.region_clubs(r)) c)
$$;

-- A role over a region without clubs stays in it with an empty list: its holder is not somebody who waits for a role.
CREATE OR REPLACE VIEW platform.staff_role AS
  SELECT g.staff_user_id, NULL::uuid AS identity_id, g.role_id, g.clubs, NULL::uuid AS region_id, NULL::text AS by_group FROM platform.role_grant g
  UNION ALL
  SELECT i.staff_user_id, i.id, g.role_id, g.clubs, NULL::uuid, coalesce(nullif(g.label, ''), g.group_value) FROM platform.staff_identity i
  JOIN platform.sign_in_provider p ON p.id = i.provider_id AND p.on_at IS NOT NULL
  JOIN platform.group_rule g ON g.provider_id = p.id AND g.group_value = ANY(i.groups)
  UNION ALL
  SELECT o.staff_user_id, NULL::uuid, o.role_id, platform.region_clubs(o.region_id), o.region_id, NULL::text FROM platform.role_over o
  UNION ALL
  SELECT i.staff_user_id, i.id, o.role_id, platform.region_clubs(o.region_id), o.region_id, coalesce(nullif(o.label, ''), o.group_value) FROM platform.staff_identity i
  JOIN platform.sign_in_provider p ON p.id = i.provider_id AND p.on_at IS NOT NULL
  JOIN platform.group_over o ON o.provider_id = p.id AND o.group_value = ANY(i.groups);

-- An older program shows and saves roles without those over a region. What it could not show must not come back later.
CREATE FUNCTION platform.knows_regions() RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT coalesce(current_setting('harbor.regions', true), '') = 'known'
$$;

CREATE FUNCTION platform.roles_without_regions() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE who uuid := CASE WHEN TG_OP = 'DELETE' THEN OLD.staff_user_id ELSE NEW.staff_user_id END;
DECLARE lost jsonb;
BEGIN
  SELECT jsonb_agg(jsonb_build_object('role', r.name, 'clubs', '[]'::jsonb, 'regions', jsonb_build_array(g.name)) ORDER BY r.name, g.name) INTO lost
  FROM platform.role_over o JOIN platform.role r ON r.id = o.role_id JOIN platform.region g ON g.id = o.region_id WHERE o.staff_user_id = who;
  IF lost IS NOT NULL THEN
    DELETE FROM platform.role_over WHERE staff_user_id = who;
    INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, before, after)
      VALUES (gen_random_uuid(), '{"kind": "harbor", "name": "Harbor"}', 'staff.changed', 'staff_user', who,
        jsonb_build_object('roles', lost), jsonb_build_object('roles', '[]'::jsonb));
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER roles_without_regions AFTER INSERT OR UPDATE OR DELETE ON platform.role_grant
  FOR EACH ROW WHEN (NOT platform.knows_regions()) EXECUTE FUNCTION platform.roles_without_regions();

CREATE FUNCTION platform.drop_group_over(provider uuid, value text) RETURNS void LANGUAGE plpgsql AS $$
BEGIN
  WITH gone AS (DELETE FROM platform.group_over WHERE provider_id = provider AND (value IS NULL OR group_value = value) RETURNING *)
  INSERT INTO platform.audit_log (id, actor, action, subject_type, subject_id, before)
    SELECT gen_random_uuid(), '{"kind": "harbor", "name": "Harbor"}', 'group_rule.removed', 'sign_in_provider', provider,
      jsonb_build_object('group', g.group_value, 'role', r.name, 'clubs', '[]'::jsonb, 'region', x.name)
    FROM gone g JOIN platform.role r ON r.id = g.role_id JOIN platform.region x ON x.id = g.region_id;
END $$;

CREATE FUNCTION platform.groups_without_regions() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP <> 'INSERT' THEN
    PERFORM platform.drop_group_over(OLD.provider_id, OLD.group_value);
  END IF;
  IF TG_OP <> 'DELETE' THEN
    PERFORM platform.drop_group_over(NEW.provider_id, NEW.group_value);
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER groups_without_regions AFTER INSERT OR UPDATE OR DELETE ON platform.group_rule
  FOR EACH ROW WHEN (NOT platform.knows_regions()) EXECUTE FUNCTION platform.groups_without_regions();

CREATE FUNCTION platform.provider_without_regions() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  PERFORM platform.drop_group_over(NEW.id, NULL);
  RETURN NULL;
END $$;
CREATE TRIGGER provider_removed AFTER UPDATE ON platform.sign_in_provider
  FOR EACH ROW WHEN (NEW.removed_at IS NOT NULL AND OLD.removed_at IS NULL) EXECUTE FUNCTION platform.provider_without_regions();
CREATE TRIGGER provider_without_regions AFTER UPDATE ON platform.sign_in_provider
  FOR EACH ROW WHEN (NOT platform.knows_regions() AND (NEW.issuer, NEW.client_id, NEW.groups_claim) IS DISTINCT FROM (OLD.issuer, OLD.client_id, OLD.groups_claim))
  EXECUTE FUNCTION platform.provider_without_regions();
