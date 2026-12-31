-- Whether nothing has arrived from an account for three days since Harbor took a payment with it.
-- Adyen sends nothing signed while a bank debit is under way, and may only know after days what became of it.
-- Such a debit counts after 14 days, since news of it can be lost as well.
CREATE OR REPLACE FUNCTION billing.silent(account uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
DECLARE same uuid[] := ARRAY(SELECT b.id FROM billing.provider_account a JOIN billing.provider_account b ON b.id = a.id
  OR (b.provider = a.provider AND a.provider <> 'demo' AND b.key_name = a.key_name AND b.settings ->> 'merchant_account' IS NOT DISTINCT FROM a.settings ->> 'merchant_account')
  WHERE a.id = account);
  -- one row for each account, since a large club gets very many
  last timestamptz := (SELECT max(x.received_at) FROM unnest(same) s (id), LATERAL (
    SELECT n.received_at FROM billing.provider_notice n WHERE n.provider_account_id = s.id AND NOT n.found ORDER BY n.received_at DESC LIMIT 1) x);
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.provider_account WHERE id = account AND provider <> 'demo' AND state = 'on')
    AND EXISTS (SELECT 1 FROM billing.provider_account v JOIN billing.payment p ON p.club_id = v.club_id AND p.provider_account_id = v.id
      WHERE v.id = ANY (same) AND p.provider_ref IS NOT NULL AND p.created_at > greatest(last, now() - interval '40 days') AND p.created_at < now() - interval '3 days'
        AND (v.provider <> 'adyen' OR p.how <> 'bank' OR p.state <> 'pending' OR p.created_at < now() - interval '14 days'));
END $$;
