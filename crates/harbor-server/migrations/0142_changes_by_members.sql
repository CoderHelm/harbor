-- A club can keep a freeze, a change of plan or leaving for the front desk. Without a choice members do it by themselves, as far as
-- the same rule allows it.
UPDATE catalog.kind SET definition = jsonb_set(definition, '{fields}', (
  SELECT jsonb_agg(x.field ORDER BY x.place, x.own) FROM (
    SELECT f AS field, n AS place, 0 AS own FROM jsonb_array_elements(definition -> 'fields') WITH ORDINALITY l(f, n)
    UNION ALL
    SELECT v.f::jsonb, n, 1 FROM jsonb_array_elements(definition -> 'fields') WITH ORDINALITY l(f, n) JOIN (VALUES
      ('freeze_policy', 'paper', $j${ "name": "desk_only", "label": "Only at the front desk", "type": "yes_no", "start": false, "help": "Members then see how to reach the club. Otherwise they freeze by themselves, inside this rule.", "section": "When" }$j$),
      ('cancel_policy', 'cooling_days', $j${ "name": "desk_only", "label": "Only at the front desk", "type": "yes_no", "start": false, "help": "Members still see their last day, what leaving costs and how to reach the club.", "section": "When" }$j$),
      ('plan_change', 'no_cheaper', $j${ "name": "desk_only", "label": "Only at the front desk", "type": "yes_no", "start": false, "help": "Members then see how to reach the club. Otherwise they change by themselves to a plan that people can join online." }$j$)
    ) v (kind, after, f) ON v.kind = code AND l.f ->> 'name' = v.after) x))
WHERE code IN ('freeze_policy', 'cancel_policy', 'plan_change');

-- What a member agreed to when they changed their membership by themselves, in the words they saw.
CREATE TABLE memberships.agreed (
  id             uuid PRIMARY KEY,
  membership_id  uuid NOT NULL REFERENCES memberships.membership (id),
  -- the change that was made or taken back
  change_id      uuid NOT NULL,
  says           text[] NOT NULL CHECK (cardinality(says) > 0),
  agreed_at      timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX agreed_membership ON memberships.agreed (membership_id, agreed_at);
CREATE TRIGGER agreed_only_added_to BEFORE UPDATE OR DELETE OR TRUNCATE ON memberships.agreed FOR EACH STATEMENT EXECUTE FUNCTION platform.only_added_to();
