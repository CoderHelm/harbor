-- What the page over all clubs asked before it had lists of its own. It reads every payment and every line of the books.
SELECT to_jsonb(x) - 'club' FROM (
WITH usual AS MATERIALIZED (
  SELECT provider_account_id, first, (percentile_disc(0.95) WITHIN GROUP (ORDER BY took))::int AS days FROM (
    SELECT o.provider_account_id, o.arrived_on, greatest(o.arrived_on - (p.settled_at AT TIME ZONE c.time_zone)::date, 1) AS took,
      min(o.arrived_on) OVER every AS first, max(o.arrived_on) OVER every AS last
    FROM billing.payout o JOIN billing.payout_line l ON l.payout_id = o.id AND l.kind = 'payment' JOIN billing.payment p ON p.id = l.payment_id JOIN platform.club c ON c.id = p.club_id
    WINDOW every AS (PARTITION BY o.provider_account_id)) x
  WHERE arrived_on > last - 90 GROUP BY provider_account_id, first), owing AS MATERIALIZED (SELECT a.club_id, count(*) AS debts, sum(o.open_minor)::bigint AS debts_minor FROM billing.account a JOIN (SELECT account_id, sum(amount_minor)::bigint AS open_minor FROM billing.ledger_entry WHERE ledger_code = 'receivable' GROUP BY account_id HAVING sum(amount_minor) > 0) o ON o.account_id = a.id GROUP BY a.club_id)
         SELECT c.id AS club_id, c.name AS club, c.currency::text AS currency, coalesce(o.debts, 0) AS debts, coalesce(o.debts_minor, 0) AS debts_minor, d.needs_person,
           (SELECT count(*) FROM billing.write_off w JOIN billing.debt_case x ON x.id = w.case_id WHERE x.club_id = c.id AND w.state = 'asked') AS write_offs,
           (SELECT count(*) FROM billing.payment WHERE club_id = c.id AND state IN ('sent', 'unknown') AND NOT (cause = 'link' AND state = 'sent'))
             + (SELECT count(*) FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE p.club_id = c.id AND r.state IN ('sent', 'unknown')) AS unanswered,
           (SELECT count(*) FROM billing.payment p WHERE p.club_id = c.id AND (p.look IS NOT NULL OR (p.cause <> 'link' AND p.found_ref IS NULL AND p.state IN ('sent', 'unknown', 'pending') AND NOT (p.state = 'unknown' AND p.provider_ref IS NOT NULL)
             AND p.created_at < now() - CASE WHEN p.state = 'pending' THEN interval '240 hours' WHEN p.provider = 'adyen' AND p.terminal_id IS NULL THEN interval '20 hours' ELSE interval '48 hours' END)
             OR (SELECT d.created_at + CASE WHEN d.reason = 'The money has not reached the provider.' THEN interval '0' ELSE interval '10 days' END FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'open' AND d.provider_ref LIKE 'capture:%') <= now())) AS look,
           (SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = c.id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop')) AS decide,
           (SELECT count(*) FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE p.club_id = c.id AND f.lifted_at IS NULL AND f.next IN ('person', 'stop') AND p.how = 'card'
              AND f.answer_by > now() AND f.answer_by < now() + interval '3 days' AND CASE WHEN EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id)
                THEN EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.state = 'open' AND d.provider_ref NOT LIKE 'capture:%') ELSE f.kind IN ('inquiry', 'incoming') END) AS answer_soon,
           (SELECT count(*) FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
              WHERE v.club_id = c.id AND l.problem IS NOT NULL AND l.settled_by IS NULL) + (SELECT count(*) FROM billing.deposit WHERE club_id = c.id AND state = 'waiting') AS unmatched,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line
              WHERE club_id = c.id AND entry_date >= date_trunc('month', t.today)::date AND kind IN ('payment', 'refund') AND ledger_code IN ('clearing', 'undeposited', 'bank', 'unmatched')) AS collected_minor,
           (SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_line WHERE club_id = c.id AND ledger_code IN ('clearing', 'undeposited')) AS on_the_way_minor,
           m.late, m.to_deposit, m.to_deposit_minor,
           (SELECT max(o.arrived_on) FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = c.id) AS last_payout_on,
           array_remove(ARRAY[
             CASE WHEN NOT EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = c.id AND state = 'on') THEN 'provider' END,
             CASE WHEN s.address IS NULL THEN 'address' END,
             CASE WHEN NOT EXISTS (SELECT 1 FROM billing.by_itself WHERE club_id = c.id) AND NOT EXISTS (SELECT 1 FROM platform.run_by WHERE club_id = c.id AND area = 'payments' AND runner = 'there') THEN 'by_itself' END], NULL) AS missing
         FROM platform.club c LEFT JOIN billing.club_settings s ON s.club_id = c.id LEFT JOIN owing o ON o.club_id = c.id
         CROSS JOIN LATERAL (SELECT (now() AT TIME ZONE c.time_zone)::date AS today) t
         CROSS JOIN LATERAL (SELECT count(*) FILTER (WHERE billing.needs_person(debt_case)) AS needs_person
           FROM billing.debt_case WHERE club_id = c.id AND state = 'open') d
         CROSS JOIN LATERAL (SELECT count(*) FILTER (WHERE by_card) AS late, count(*) FILTER (WHERE NOT by_card) AS to_deposit, coalesce(sum(kept) FILTER (WHERE NOT by_card), 0)::bigint AS to_deposit_minor
           FROM (SELECT p.how IN ('card', 'bank') AS by_card, p.taken_minor - (SELECT coalesce(sum(amount_minor), 0) FROM billing.refund WHERE payment_id = p.id AND state = 'done') AS kept
             FROM billing.payment p LEFT JOIN usual u ON u.provider_account_id = p.provider_account_id
             CROSS JOIN LATERAL (SELECT coalesce(p.received_on, (p.settled_at AT TIME ZONE c.time_zone)::date) AS on, (now() AT TIME ZONE c.time_zone)::date AS today) t
             WHERE p.club_id = c.id AND p.state = 'paid' AND p.cause <> 'history' AND CASE WHEN p.how IN ('card', 'bank') THEN p.how IN ('card', 'bank') AND t.on + u.days < t.today AND t.on + u.days >= u.first
  AND NOT EXISTS (SELECT 1 FROM billing.payout_line WHERE payment_id = p.id) AND NOT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = p.id AND state <> 'won')
               ELSE p.cause <> 'deposit' AND NOT EXISTS (SELECT 1 FROM billing.deposit_payment WHERE payment_id = p.id) END) w WHERE kept > 0) m
         WHERE $1::uuid[] IS NULL OR c.id = ANY($1) ORDER BY c.name, c.id
) x
