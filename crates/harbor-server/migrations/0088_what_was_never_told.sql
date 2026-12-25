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
-- The payment that a notice names, although Harbor could not act on it. Its card is held until somebody has looked, once for each notice.
ALTER TABLE billing.provider_notice ADD COLUMN payment_id uuid REFERENCES billing.payment (id);
CREATE INDEX provider_notice_names ON billing.provider_notice (payment_id) WHERE payment_id IS NOT NULL;
ALTER TABLE billing.payment_failure DROP CONSTRAINT payment_failure_kind_check;
-- news: the provider said something about the payment that Harbor could not act on
ALTER TABLE billing.payment_failure ADD CONSTRAINT payment_failure_kind_check CHECK (kind IN ('declined', 'returned', 'inquiry', 'fraud_report', 'incoming', 'dispute', 'news'));
CREATE INDEX provider_notice_at ON billing.provider_notice (provider_account_id, received_at DESC);
CREATE INDEX provider_notice_found ON billing.provider_notice (provider_account_id, received_at DESC) WHERE found;
CREATE INDEX provider_notice_kept ON billing.provider_notice (provider_account_id, received_at DESC) WHERE outcome IN ('waiting', 'not_ours', 'several', 'other_club', 'unknown', 'left_out');
CREATE INDEX provider_notice_waits_for ON billing.provider_notice ((coalesce(about -> 'dispute' ->> 'payment_ref', about -> 'warned' ->> 'payment_ref'))) WHERE outcome IN ('waiting', 'left_out');

-- News comes with the provider's own reference, and is looked up by it.
CREATE INDEX payment_provider_ref ON billing.payment (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX refund_provider_ref ON billing.refund (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX dispute_provider_ref ON billing.dispute (provider_ref);

-- Whether nothing has arrived for three days from an account that Harbor took payments with.
CREATE FUNCTION billing.silent(account uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
DECLARE same uuid[] := ARRAY(SELECT b.id FROM billing.provider_account a JOIN billing.provider_account b ON b.id = a.id
  OR (b.provider = a.provider AND a.provider <> 'demo' AND b.key_name = a.key_name AND b.settings ->> 'merchant_account' IS NOT DISTINCT FROM a.settings ->> 'merchant_account')
  WHERE a.id = account);
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.provider_account WHERE id = account AND provider <> 'demo' AND state = 'on')
    AND NOT EXISTS (SELECT 1 FROM billing.provider_notice n WHERE n.provider_account_id = ANY (same) AND NOT n.found AND n.received_at > now() - interval '3 days')
    AND EXISTS (SELECT 1 FROM billing.provider_account v JOIN billing.payment p ON p.club_id = v.club_id AND p.provider_account_id = v.id
      WHERE v.id = ANY (same) AND p.provider_ref IS NOT NULL AND p.created_at BETWEEN now() - interval '6 days' AND now() - interval '3 days');
END $$;

-- Payments whose failure may not have been read yet. It stays short however many payments there are.
CREATE TABLE billing.unread (
  payment_id  uuid PRIMARY KEY REFERENCES billing.payment (id) ON DELETE CASCADE
);
INSERT INTO billing.unread SELECT payment_id FROM billing.unread_failure;
CREATE FUNCTION billing.to_read() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_TABLE_NAME = 'payment_failure' AND TG_OP = 'INSERT' THEN
    DELETE FROM billing.unread u WHERE u.payment_id = NEW.payment_id;
  ELSE
    INSERT INTO billing.unread SELECT p.id FROM billing.payment p
      WHERE p.id = (to_jsonb(coalesce(NEW, OLD)) ->> TG_ARGV[0])::uuid AND p.cause <> 'history' AND NOT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.payment_id = p.id)
      ON CONFLICT DO NOTHING;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER to_read AFTER INSERT OR UPDATE OF state, cause, method_id ON billing.payment FOR EACH ROW
  WHEN (NEW.state = 'declined' AND NEW.method_id IS NOT NULL AND NEW.cause <> 'history') EXECUTE FUNCTION billing.to_read('id');
CREATE TRIGGER to_read AFTER INSERT OR UPDATE OF state ON billing.dispute FOR EACH ROW WHEN (NEW.state <> 'won') EXECUTE FUNCTION billing.to_read('payment_id');
CREATE TRIGGER is_read AFTER INSERT OR DELETE ON billing.payment_failure FOR EACH ROW EXECUTE FUNCTION billing.to_read('payment_id');
CREATE OR REPLACE VIEW billing.unread_failure AS
  SELECT p.id AS payment_id, p.account_id, p.method_id, p.how, d.state AS dispute, p.decline_code, coalesce(d.updated_at, p.settled_at, p.created_at) AS happened_at
  FROM billing.unread u JOIN billing.payment p ON p.id = u.payment_id LEFT JOIN LATERAL (
    SELECT x.state, x.updated_at FROM billing.dispute x WHERE x.payment_id = p.id AND x.state <> 'won' ORDER BY x.state = 'open' DESC, x.updated_at DESC LIMIT 1) d ON true
  WHERE p.cause <> 'history' AND (d.state IS NOT NULL OR (p.state = 'declined' AND p.method_id IS NOT NULL))
    AND NOT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.payment_id = p.id);
