-- A right of its own to see what one member owes and paid, without the billing of the whole club.

-- Working on the bills of a club now takes seeing them. Whoever did it read them in every answer, so they keep that.
UPDATE platform.role SET permissions = permissions || '{billing.read}'
WHERE 'billing.write' = ANY(permissions) AND NOT 'billing.read' = ANY(permissions);

UPDATE platform.role SET permissions = permissions || '{accounts.read}' WHERE 'billing.read' = ANY(permissions);
UPDATE platform.api_key SET permissions = permissions || '{accounts.read}' WHERE 'billing.read' = ANY(permissions);
UPDATE platform.help_grant SET permissions = permissions || '{accounts.read}' WHERE 'billing.read' = ANY(permissions);

-- Reports count whole clubs, so they have a right of their own. Each asks for what it is made of as well.
UPDATE platform.role SET permissions = permissions || '{reports.read}' WHERE 'billing.read' = ANY(permissions);
UPDATE platform.role SET offered = offered || '{reports.read}' WHERE name = 'Schedule manager' AND NOT everything AND NOT 'reports.read' = ANY(permissions);

-- What a release thinks a role should no longer have, and left alone. The next change of the role answers it.
ALTER TABLE platform.role ADD COLUMN offered_away text[] NOT NULL DEFAULT '{}';

UPDATE platform.role r SET offered_away = ARRAY(SELECT p FROM unnest(less.gone) p WHERE p = ANY(r.permissions))
FROM (VALUES
  ('Front desk', '{billing.read,reports.read,content.read}'::text[]),
  ('Member services', '{billing.read,billing.books,reports.read,content.read}'),
  ('Schedule manager', '{content.read}'),
  ('Read only', '{billing.read,reports.read}')) less (name, gone)
WHERE r.name = less.name AND NOT r.everything;

-- Where nobody works yet, the roles begin as they are meant to be. Everywhere else somebody is asked.
UPDATE platform.role SET permissions = ARRAY(SELECT p FROM unnest(permissions) WITH ORDINALITY x (p, n) WHERE p <> ALL(offered_away) ORDER BY n), offered_away = '{}'
WHERE offered_away <> '{}' AND NOT EXISTS (SELECT 1 FROM platform.staff_user);
UPDATE platform.role SET permissions = permissions || '{reports.read}', offered = array_remove(offered, 'reports.read')
WHERE 'reports.read' = ANY(offered) AND NOT EXISTS (SELECT 1 FROM platform.staff_user);

-- A page that was open during the update may not save what it knew over this.
UPDATE platform.role SET version = version + 1, updated_at = now()
WHERE ('accounts.read' = ANY(permissions) OR 'reports.read' = ANY(offered) OR offered_away <> '{}') AND EXISTS (SELECT 1 FROM platform.staff_user);
