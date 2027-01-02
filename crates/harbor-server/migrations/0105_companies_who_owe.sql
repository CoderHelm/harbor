-- What is said about a debt is the same for a company as for a person. Nothing is kept for companies: there are few of
-- them, so it is worked out when somebody asks. Without a person, a row is about a company.
CREATE OR REPLACE VIEW billing.to_unpaid AS
  SELECT o.account_id, o.person_id, v.late_since,
    CASE WHEN a.collect = 'invoice' THEN 'invoice' WHEN NOT EXISTS (SELECT 1 FROM billing.payment_method m WHERE m.account_id = a.id AND m.is_default) THEN 'no_method'
      WHEN d.id IS NOT NULL THEN coalesce((SELECT CASE f.cause WHEN 'no_money' THEN 'funds' WHEN 'closed' THEN 'closed' WHEN 'expired' THEN 'expired' ELSE 'declined' END
        FROM billing.last_failure(a.id, d.created_at) f WHERE f.id IS NOT NULL), (SELECT 'declined' FROM billing.last_try(a.id) l WHERE l.state = 'declined')) END AS why,
    (SELECT count(*) FROM billing.payment p WHERE p.account_id = a.id AND p.created_at >= d.created_at - interval '1 minute' AND p.how IN ('card', 'bank'))::int AS tries,
    (SELECT max(x.done_on) FROM billing.debt_step_done x WHERE x.case_id = d.id AND x.action = 'message') AS told_on, v.invoices::int
  FROM billing.owing o JOIN billing.account a ON a.id = o.account_id LEFT JOIN billing.debt_case d ON d.account_id = a.id AND d.state = 'open'
    CROSS JOIN LATERAL billing.unpaid_since(a.id) v
  WHERE o.open_minor > 0;
