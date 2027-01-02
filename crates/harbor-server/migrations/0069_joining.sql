-- What a plan asks for once, on joining, and whether it includes coaching sessions.
UPDATE catalog.kind SET definition = jsonb_set(definition, '{fields}', (
  SELECT jsonb_agg(x.field ORDER BY x.place, x.own) FROM (
    SELECT CASE WHEN f ->> 'name' = 'at_clubs' THEN jsonb_set(f, '{fields}', f -> 'fields' || $j$[
        { "name": "joining_fee", "label": "Joining fee", "type": "money" }]$j$::jsonb) ELSE f END AS field, n AS place, 0 AS own
      FROM jsonb_array_elements(definition -> 'fields') WITH ORDINALITY l(f, n)
    UNION ALL
    SELECT v.f::jsonb, n, v.own FROM jsonb_array_elements(definition -> 'fields') WITH ORDINALITY l(f, n) JOIN (VALUES
      ('people_covered', 1, $j${ "name": "coaching", "label": "Coaching sessions are included", "type": "yes_no", "start": false, "section": "Terms" }$j$),
      ('notice_days', 1, $j${ "name": "joining_fee", "label": "Joining fee", "type": "money", "help": "Paid once, with the first bill. Leave it empty for none.", "section": "Terms" }$j$),
      ('notice_days', 2, $j${ "name": "joining_fee_tax", "label": "Tax on the joining fee", "type": "choice", "start": "plan", "section": "Terms",
        "options": [{ "value": "plan", "label": "As for the plan" }, { "value": "fees", "label": "As for other fees" }] }$j$)) v (after, own, f) ON l.f ->> 'name' = v.after) x))
  WHERE code = 'plan';
ALTER TABLE catalog.plan ADD COLUMN joining_fee jsonb, ADD COLUMN joining_fee_tax text, ADD COLUMN coaching boolean NOT NULL DEFAULT false;

-- The fee on joining at a club: the club's own line first, and never an amount in another currency.
CREATE FUNCTION catalog.joining_fee_at(p catalog.plan, club uuid, currency text) RETURNS bigint LANGUAGE sql STABLE AS $f$
  SELECT (fee ->> 'amount_minor')::bigint FROM (SELECT coalesce(
    (SELECT l -> 'joining_fee' FROM jsonb_array_elements(p.at_clubs) l WHERE l -> 'clubs' ? club::text LIMIT 1), p.joining_fee) AS fee) x
  WHERE fee ->> 'currency' = joining_fee_at.currency
$f$;

-- Plans that include coaching already say so from now on, in their versions and in drafts of them.
COMMENT ON TABLE bookings.plan_entitlement IS 'No longer read. The published plan says it.';
DO $$
DECLARE
  harbor jsonb := '{"kind": "system", "name": "Harbor"}';
  v record;
  next catalog.version;
BEGIN
  -- The one that counts now and each that is planned get one after them that says it too.
  FOR v IN SELECT DISTINCT ON (s.item_id, s.starts_on) s.* FROM catalog.standing_version s
      WHERE s.item_id IN (SELECT plan_id FROM bookings.plan_entitlement WHERE entitlement = 'coaching') ORDER BY s.item_id, s.starts_on, s.number DESC LOOP
    CONTINUE WHEN v.retires;
    INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
      VALUES (gen_random_uuid(), v.item_id, (SELECT max(number) + 1 FROM catalog.version WHERE item_id = v.item_id), v.title, v.body || '{"coaching": true}', v.clubs, v.starts_on,
        'import', jsonb_build_array(harbor), harbor)
      RETURNING * INTO next;
    UPDATE catalog.due SET version_id = next.id WHERE version_id = v.id;
    UPDATE catalog.draft SET based_on = next.number WHERE item_id = v.item_id AND based_on = v.number;
    UPDATE catalog.plan SET coaching = true, content_version_id = next.id WHERE content_version_id = v.id;
  END LOOP;
  UPDATE catalog.draft SET body = body || '{"coaching": true}', version = version + 1, updated_at = now()
    WHERE item_id IN (SELECT plan_id FROM bookings.plan_entitlement WHERE entitlement = 'coaching') AND NOT retires;
END $$;
