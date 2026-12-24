-- What each of many memberships is charged to, worked out together. It answers what billing.pays_with answers for one, by the
-- same rule. That one stays as it is, because a query over a list takes twice as long to begin when it is asked for a single one.

CREATE INDEX payment_method_account ON billing.payment_method (account_id);

CREATE FUNCTION billing.pays_with_each(memberships uuid[]) RETURNS TABLE (membership_id uuid, method_id uuid, kind text, rule text) LANGUAGE sql STABLE AS $$
  SELECT o.id,
    CASE x.way WHEN 'named' THEN named.id WHEN 'usual' THEN usual.id END,
    CASE x.way WHEN 'named' THEN named.kind WHEN 'usual' THEN usual.kind END,
    CASE x.way
      WHEN 'other_payer' THEN 'other_payer'
      WHEN 'named' THEN 'named'
      WHEN 'usual' THEN CASE WHEN h.payment_method_id IS NULL AND h.payment_method_was IS NULL THEN 'usual' ELSE 'usual_instead' END
      ELSE (SELECT CASE WHEN count(*) FILTER (WHERE p.said_default) > 1 THEN 'several_usual' WHEN count(*) > 0 THEN 'no_usual' ELSE 'no_method' END
        FROM billing.payment_method p WHERE p.account_id = h.account_id AND billing.usable(p, d.today))
    END
  FROM unnest($1) o(id)
  LEFT JOIN memberships.membership h ON h.id = o.id
  LEFT JOIN LATERAL (SELECT billing.today(h.club_id) AS today OFFSET 0) d ON true
  LEFT JOIN billing.payment_method named ON named.id = h.payment_method_id
  LEFT JOIN billing.payment_method usual ON usual.account_id = h.account_id AND usual.is_default AND usual.ended_at IS NULL AND (usual.ended_on IS NULL OR usual.ended_on > d.today)
  CROSS JOIN LATERAL (SELECT CASE
    WHEN named.id IS NOT NULL AND named.account_id <> h.account_id THEN 'other_payer'
    WHEN named.id IS NOT NULL AND billing.usable(named, d.today) THEN 'named'
    WHEN usual.id IS NOT NULL THEN 'usual' END AS way) x
$$;
