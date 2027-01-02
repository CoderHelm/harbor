-- What is owed without a bill, such as something put on the account at the desk or a balance brought along, had no day and was
-- late at once. It is due on the day it was put on the account, and the days of grace count from there.

-- What a payer owes that no bill asks for. A bill of another system without a day asks for nothing.
CREATE FUNCTION billing.without_bill(payer uuid) RETURNS bigint LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN greatest(0, (SELECT coalesce(sum(e.amount_minor), 0) FROM billing.ledger_entry e WHERE e.account_id = payer AND e.ledger_code = 'receivable')
    - (SELECT coalesce(sum(i.open_minor), 0) FROM billing.invoice_standing i WHERE i.account_id = payer AND i.open_minor > 0)
    - (SELECT coalesce(sum(o.open_minor), 0) FROM billing.old_invoice o WHERE o.account_id = payer AND o.open_minor > 0 AND o.due_on IS NOT NULL))::bigint;
END $$;

-- The parts of it that are still open, by the day they were put on the account. Money received pays the oldest first. What came
-- back at the desk is taken off its own sale, and a balance that was brought again counts only for what is new. What is owed
-- again after a refund or a dispute is no new charge.
CREATE FUNCTION billing.put_on(payer uuid, minor bigint) RETURNS TABLE (day date, open_minor bigint) LANGUAGE plpgsql STABLE AS $$
BEGIN
  RETURN QUERY SELECT n.day, least(n.minor, put_on.minor - n.newer)::bigint FROM (
      SELECT p.day, p.minor, coalesce(sum(p.minor) OVER (ORDER BY p.day DESC, p.thing ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING), 0) AS newer FROM (
        SELECT min(e.entry_date) AS day, sum(e.amount_minor) AS minor, coalesce(s.returns_id, t.source_id) AS thing
          FROM billing.ledger_entry e LEFT JOIN billing.ledger_txn t ON t.id = e.txn_id LEFT JOIN desk.sale s ON t.kind = 'desk_return' AND s.id = t.source_id
          WHERE e.account_id = payer AND e.ledger_code = 'receivable' AND (t.id IS NULL OR t.kind = 'desk_return'
            OR (e.amount_minor > 0 AND t.kind NOT IN ('invoice', 'overpaid', 'write_off', 'refund', 'dispute_lost')))
          GROUP BY coalesce(s.returns_id, t.source_id), CASE WHEN t.id IS NULL THEN e.entry_date END) p
      WHERE p.minor > 0) n
    WHERE n.newer < put_on.minor;
END $$;

-- How much of it was put on the account on this day or later.
CREATE FUNCTION billing.put_on_since(payer uuid, minor bigint, since date) RETURNS bigint LANGUAGE sql STABLE AS $$
  SELECT coalesce(sum(p.open_minor), 0)::bigint FROM billing.put_on(payer, minor) p WHERE p.day >= since
$$;

CREATE OR REPLACE FUNCTION billing.overdue(account uuid, before date) RETURNS bigint LANGUAGE plpgsql STABLE AS $$
DECLARE late bigint; loose bigint;
BEGIN
  SELECT least(o.owes, o.owes - s.open + s.late - l.later), o.owes - s.open - l.dated INTO late, loose
    FROM (SELECT coalesce(sum(e.amount_minor), 0) AS owes FROM billing.ledger_entry e WHERE e.account_id = account AND e.ledger_code = 'receivable') o,
      (SELECT coalesce(sum(i.open_minor), 0) AS open, coalesce(sum(billing.late(i.id, before)), 0) AS late FROM billing.invoice_standing i WHERE i.account_id = account AND i.open_minor > 0) s,
      (SELECT coalesce(sum(i.open_minor) FILTER (WHERE i.due_on >= before), 0) AS later, coalesce(sum(i.open_minor) FILTER (WHERE i.due_on IS NOT NULL), 0) AS dated
        FROM billing.old_invoice i WHERE i.account_id = account AND i.open_minor > 0) l;
  IF loose > 0 THEN
    late := late - billing.put_on_since(account, loose, before);
  END IF;
  RETURN greatest(0, late);
END $$;

-- The day the oldest part of what somebody owes had to be paid, for the lists.
CREATE OR REPLACE FUNCTION billing.unpaid_since(payer uuid) RETURNS TABLE (late_since date, invoices bigint) LANGUAGE sql STABLE AS $$
  SELECT min(x.due_on), count(*) FILTER (WHERE x.bill) FROM (
    SELECT CASE WHEN p.id IS NULL THEN i.due_on ELSE (SELECT min(t.due_on) FROM (SELECT due_on, sum(amount_minor) OVER (ORDER BY due_on, position) AS so_far FROM billing.installment WHERE plan_id = p.id) t
        WHERE t.so_far > p.total_minor - i.open_minor) END AS due_on, true AS bill
      FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id WHERE i.account_id = payer AND i.open_minor > 0
    UNION ALL SELECT o.due_on, true FROM billing.old_invoice o WHERE o.account_id = payer AND o.open_minor > 0
    UNION ALL SELECT p.day, false FROM billing.without_bill(payer) w, billing.put_on(payer, w) p WHERE w > 0) x
$$;
UPDATE billing.unpaid u SET late_since = (SELECT s.late_since FROM billing.unpaid_since(u.account_id) s) WHERE billing.without_bill(u.account_id) > 0;
