-- Rights of their own: selling and freezing, going against the terms, and seeing the books.

-- A role that could change memberships could do both, so it keeps them.
UPDATE platform.role SET permissions = permissions || '{memberships.sell,memberships.except}'
WHERE 'memberships.write' = ANY(permissions);
-- For a key and for support, no exceptions: those are for a person of the club.
UPDATE platform.api_key SET permissions = permissions || '{memberships.sell}' WHERE 'memberships.write' = ANY(permissions);
UPDATE platform.help_grant SET permissions = permissions || '{memberships.sell}' WHERE 'memberships.write' = ANY(permissions);

-- Whoever sees the bills and works on them.
UPDATE platform.role SET permissions = permissions || '{billing.books}' WHERE permissions @> '{billing.read,billing.write}';

-- What a release thinks a role should have and did not give it. The next change of the role answers it.
ALTER TABLE platform.role ADD COLUMN offered text[] NOT NULL DEFAULT '{}';

-- Where nobody works yet, the roles begin as they are meant to be. Everywhere else they are only offered it.
UPDATE platform.role SET permissions = permissions || '{memberships.sell}'
WHERE name = 'Front desk' AND NOT 'memberships.sell' = ANY(permissions) AND NOT EXISTS (SELECT 1 FROM platform.staff_user);
UPDATE platform.role SET permissions = array_remove(permissions, 'memberships.except')
WHERE name = 'Member services' AND NOT EXISTS (SELECT 1 FROM platform.staff_user);
UPDATE platform.role SET offered = '{memberships.sell}'
WHERE name = 'Front desk' AND NOT everything AND NOT 'memberships.sell' = ANY(permissions);

-- A page that was open during the update may not save what it knew over this.
UPDATE platform.role SET version = version + 1, updated_at = now()
WHERE (permissions && '{memberships.sell,billing.books}' OR offered <> '{}') AND EXISTS (SELECT 1 FROM platform.staff_user);
