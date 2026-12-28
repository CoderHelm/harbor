-- A person may say of one run that the cards its provider does not know at one account are really gone. The run then goes on past
-- them. It says nothing about any payer: whoever such a card belongs to still waits for a decision.

CREATE TABLE billing.run_gone (
  id                  uuid PRIMARY KEY,
  run_id              uuid NOT NULL REFERENCES billing.run (id),
  provider_account_id uuid NOT NULL REFERENCES billing.provider_account (id),
  reason              text NOT NULL CHECK (reason <> ''),
  said_by             jsonb NOT NULL,
  said_at             timestamptz NOT NULL DEFAULT now(),
  -- it was said about the account as it was then
  account_version     int NOT NULL
);
CREATE INDEX run_gone_run ON billing.run_gone (run_id, provider_account_id, said_at DESC);

-- Whether the account took a card since the run began that was stored before. One that was stored later may be the first in
-- another account, and what was taken before the account was changed or refused says nothing about it as it is now.
CREATE FUNCTION billing.takes_old_cards(run uuid, account uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.run r JOIN billing.provider_account o ON o.id = takes_old_cards.account
      JOIN billing.payment p ON p.club_id = o.club_id AND p.created_at >= greatest(r.started_at, o.updated_at,
        (SELECT max(coalesce(x.ended_at, 'infinity')) FROM billing.provider_refusal x WHERE x.provider_account_id = o.id))
      JOIN billing.payment_method m ON m.id = p.method_id AND m.created_at < r.started_at
    WHERE r.id = takes_old_cards.run AND p.provider_account_id = o.id AND p.state = 'paid')
$$;

-- The accounts at which an unknown card does not pause this run.
CREATE FUNCTION billing.said_gone(run uuid) RETURNS SETOF uuid LANGUAGE sql STABLE AS $$
  SELECT DISTINCT o.id FROM billing.run_gone g JOIN billing.provider_account o ON o.id = g.provider_account_id
  WHERE g.run_id = said_gone.run AND o.state = 'on' AND o.version = g.account_version
    AND NOT EXISTS (SELECT 1 FROM billing.provider_refusal x WHERE x.provider_account_id = o.id AND (x.ended_at IS NULL OR x.ended_at > g.said_at))
    AND billing.takes_old_cards(g.run_id, o.id)
$$;

-- Whether this payment was taken and nobody has taken it back or asks for it.
CREATE FUNCTION billing.stands(taken uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT p.state = 'paid' AND NOT EXISTS (SELECT 1 FROM billing.dispute d WHERE d.payment_id = p.id AND d.state <> 'won')
    AND NOT EXISTS (SELECT 1 FROM billing.refund r WHERE r.payment_id = p.id AND r.state <> 'failed')
  FROM billing.payment p WHERE p.id = taken
$$;

-- The payment that paid what a refused charge was for: its bill or as much of it, or without one at least as much. The same card
-- comes first when it paid all of that, in one or in several payments. Of several the last one is named.
CREATE FUNCTION billing.paid_since(refused uuid) RETURNS TABLE (payment_id uuid, same_card boolean) LANGUAGE sql STABLE AS $$
  WITH later AS (
    SELECT n.id, n.created_at, p.amount_minor AS asked, p.invoice_id IS NOT NULL AND i.open_minor <= 0 AS closed,
      coalesce(n.method_id = ANY (billing.same_card(p.method_id)) AND n.provider_account_id = p.provider_account_id AND n.created_at > p.created_at, false) AS by_card,
      CASE WHEN p.invoice_id IS NULL THEN CASE WHEN n.invoice_id IS NULL THEN n.taken_minor END
        ELSE (SELECT sum(s.amount_minor)::bigint FROM billing.settlement s WHERE s.source_id = n.id AND s.kind = 'payment' AND s.invoice_id = p.invoice_id) END AS paid
    FROM billing.payment p JOIN billing.payment n ON n.account_id = p.account_id AND n.id <> p.id AND n.state = 'paid' AND coalesce(n.settled_at, n.created_at) > p.created_at
      LEFT JOIN billing.invoice_standing i ON i.id = p.invoice_id
    WHERE p.id = refused AND billing.stands(n.id)
  ), added AS (
    SELECT l.*, l.by_card AND (l.paid >= l.asked OR EXISTS (SELECT 1 FROM billing.payment p WHERE p.id = refused AND p.invoice_id IS NOT NULL)
      AND sum(l.paid) FILTER (WHERE l.by_card) OVER () >= l.asked) AS card_paid
    FROM later l WHERE l.paid > 0
  )
  SELECT a.id, a.card_paid FROM added a WHERE a.closed OR a.paid >= a.asked OR a.card_paid
  ORDER BY a.card_paid DESC, a.paid >= a.asked DESC, a.created_at DESC, a.id DESC LIMIT 1
$$;

-- Whether what a refused charge was for is not owed any more, however it was settled.
CREATE FUNCTION billing.is_covered(refused uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.paid_since(p.id)) OR CASE
    WHEN p.invoice_id IS NOT NULL THEN NOT EXISTS (SELECT 1 FROM billing.invoice_standing i WHERE i.id = p.invoice_id AND i.open_minor > 0)
    ELSE NOT EXISTS (SELECT 1 FROM billing.invoice_standing i WHERE i.account_id = p.account_id AND i.open_minor > 0 AND i.created_at <= p.created_at)
      AND billing.overdue(p.account_id, platform.local(p.created_at, c.zone_moments, c.zone_offsets)::date + 1) = 0 END
  FROM billing.payment p JOIN platform.club c ON c.id = p.club_id WHERE p.id = refused
$$;

-- The same as before, but a refusal holds up nothing else once what it was for is settled. Its card still waits.
CREATE OR REPLACE FUNCTION billing.is_unclear(payer uuid) RETURNS boolean LANGUAGE sql STABLE AS $$
  SELECT EXISTS (SELECT 1 FROM billing.payment_failure f JOIN billing.payment_method m ON m.id = f.method_id AND m.ended_at IS NULL JOIN billing.payment p ON p.id = f.payment_id
    WHERE f.account_id = payer AND f.next = 'person' AND f.lifted_at IS NULL
      AND CASE f.kind WHEN 'refused' THEN NOT billing.is_covered(p.id) WHEN 'news' THEN p.state = 'missed' ELSE false END)
$$;
