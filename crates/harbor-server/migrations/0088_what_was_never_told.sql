-- How far a provider's own list of news has been read, for each account there. Several clubs can share one.
CREATE TABLE billing.provider_look (
  provider    text NOT NULL,
  key_name    text NOT NULL,
  -- everything before this has been read. Empty until a look has read everything once
  read_to     timestamptz,
  -- the same for the lists of disputes and fraud reports, which are read once a day
  listed_to   timestamptz,
  worked_at   timestamptz,
  -- why the last look did not read everything
  failure     text,
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (provider, key_name)
);

-- Harbor found it in the provider's list, and it had not arrived by itself.
ALTER TABLE billing.provider_notice ADD COLUMN found boolean NOT NULL DEFAULT false;
CREATE INDEX provider_notice_came ON billing.provider_notice (provider_account_id, received_at DESC) WHERE NOT found;

-- Whether nothing has arrived for three days from an account that Harbor took payments with.
CREATE FUNCTION billing.silent(account uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
DECLARE same uuid[] := ARRAY(SELECT b.id FROM billing.provider_account a JOIN billing.provider_account b ON b.id = a.id
  OR (b.provider = a.provider AND a.provider <> 'demo' AND b.key_name = a.key_name AND b.settings ->> 'merchant_account' IS NOT DISTINCT FROM a.settings ->> 'merchant_account')
  WHERE a.id = account);
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.provider_account WHERE id = account AND provider <> 'demo' AND state = 'on')
    AND EXISTS (SELECT 1 FROM billing.payment WHERE provider_account_id = ANY (same) AND provider_ref IS NOT NULL AND created_at BETWEEN now() - interval '6 days' AND now() - interval '3 days')
    AND NOT EXISTS (SELECT 1 FROM billing.provider_notice n WHERE n.provider_account_id = ANY (same) AND NOT n.found AND n.received_at > now() - interval '3 days');
END $$;
