-- Who charges a club is changed by a person. A load only says it for a club where nobody has yet, and
-- where Harbor has nothing to charge.

-- Whether Harbor charges a club. Without a word about it, it does when it has billed there or has a paid
-- membership there. The ones that arrive in this load say nothing about that.
CREATE FUNCTION billing.charged_here(club uuid, batch uuid DEFAULT NULL) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT coalesce((SELECT r.runner = 'here' FROM platform.run_by r WHERE r.club_id = club AND r.area = 'payments' LIMIT 1),
    EXISTS (SELECT 1 FROM billing.run r WHERE r.club_id = club AND r.kind = 'bill' AND r.state IN ('running', 'paused', 'done'))
    OR EXISTS (SELECT 1 FROM memberships.membership m WHERE m.club_id = club AND m.created_at < now() AND m.state <> 'ended' AND (m.ends_on IS NULL OR m.ends_on >= billing.today(club))
      AND EXISTS (SELECT 1 FROM memberships.membership_price_line l WHERE l.membership_id = m.id AND l.amount_minor > 0 AND (l.ends_on IS NULL OR l.ends_on >= billing.today(club)))
      AND NOT EXISTS (SELECT 1 FROM platform.import_record i WHERE i.file = 'memberships' AND i.target_id = m.id AND i.batch_id = batch)))
$$;

CREATE OR REPLACE FUNCTION billing.still_charged_there(memberships uuid[], methods uuid[]) RETURNS void LANGUAGE sql AS $$
  INSERT INTO platform.run_by (id, club_id, area, runner)
    SELECT gen_random_uuid(), c.club_id, 'payments', 'there'
    FROM (
      SELECT m.club_id FROM memberships.membership m WHERE m.id = ANY(memberships)
      UNION SELECT a.club_id FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id WHERE p.id = ANY(methods)
    ) c
    WHERE NOT billing.charged_here(c.club_id)
    ON CONFLICT DO NOTHING
$$;
