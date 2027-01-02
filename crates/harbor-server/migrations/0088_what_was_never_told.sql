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

-- News comes with the provider's own reference, and is looked up by it. What takes long comes first, while everybody can still read.
CREATE INDEX refund_provider_ref ON billing.refund (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX dispute_provider_ref ON billing.dispute (provider_ref);
CREATE INDEX dispute_not_won ON billing.dispute (payment_id) WHERE state <> 'won';
CREATE INDEX provider_notice_at ON billing.provider_notice (provider_account_id, received_at DESC);
CREATE INDEX provider_notice_kept ON billing.provider_notice (provider_account_id, received_at DESC) INCLUDE (outcome)
  WHERE outcome IN ('waiting', 'not_ours', 'several', 'other_club', 'unknown', 'left_out');
CREATE INDEX provider_notice_waits_for ON billing.provider_notice ((coalesce(about -> 'dispute' ->> 'payment_ref', about -> 'warned' ->> 'payment_ref'))) WHERE outcome IN ('waiting', 'left_out');
CREATE INDEX payment_provider_ref ON billing.payment (provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX payment_declined ON billing.payment (id) WHERE state = 'declined' AND method_id IS NOT NULL AND cause <> 'history';

-- Harbor found it in the provider's list, and it had not arrived by itself.
ALTER TABLE billing.provider_notice ADD COLUMN found boolean NOT NULL DEFAULT false;
-- The payment that a notice names, although Harbor could not act on it. Its card is held until somebody has looked, once for each notice.
ALTER TABLE billing.provider_notice ADD COLUMN payment_id uuid REFERENCES billing.payment (id);
CREATE INDEX provider_notice_names ON billing.provider_notice (payment_id) WHERE payment_id IS NOT NULL;
CREATE INDEX provider_notice_found ON billing.provider_notice (provider_account_id, received_at DESC) WHERE found;
ALTER TABLE billing.payment_failure DROP CONSTRAINT payment_failure_kind_check;
-- news: the provider said something about the payment that Harbor could not act on
ALTER TABLE billing.payment_failure ADD CONSTRAINT payment_failure_kind_check CHECK (kind IN ('declined', 'returned', 'inquiry', 'fraud_report', 'incoming', 'dispute', 'news', 'refused'));

-- Whether nothing has arrived from an account for three days since Harbor took a payment with it.
CREATE FUNCTION billing.silent(account uuid) RETURNS boolean LANGUAGE plpgsql STABLE AS $$
DECLARE same uuid[] := ARRAY(SELECT b.id FROM billing.provider_account a JOIN billing.provider_account b ON b.id = a.id
  OR (b.provider = a.provider AND a.provider <> 'demo' AND b.key_name = a.key_name AND b.settings ->> 'merchant_account' IS NOT DISTINCT FROM a.settings ->> 'merchant_account')
  WHERE a.id = account);
  -- one row for each account, since a large club gets very many
  last timestamptz := (SELECT max(x.received_at) FROM unnest(same) s (id), LATERAL (
    SELECT n.received_at FROM billing.provider_notice n WHERE n.provider_account_id = s.id AND NOT n.found ORDER BY n.received_at DESC LIMIT 1) x);
BEGIN
  RETURN EXISTS (SELECT 1 FROM billing.provider_account WHERE id = account AND provider <> 'demo' AND state = 'on')
    AND EXISTS (SELECT 1 FROM billing.provider_account v JOIN billing.payment p ON p.club_id = v.club_id AND p.provider_account_id = v.id
      WHERE v.id = ANY (same) AND p.provider_ref IS NOT NULL AND p.created_at > greatest(last, now() - interval '40 days') AND p.created_at < now() - interval '3 days');
END $$;

-- Payments whose failure may not have been read yet. It stays short however many payments there are.
CREATE TABLE billing.unread (
  payment_id  uuid PRIMARY KEY REFERENCES billing.payment (id) ON DELETE CASCADE
);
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

-- Puts what is missing on that list, for the next failed payments after this one. Says how far it came, or nothing at the end, and which were missing.
CREATE FUNCTION billing.mend_unread(after uuid, many int, OUT upto uuid, OUT missing uuid[]) LANGUAGE sql AS $$
  WITH ones AS (
    SELECT x.id FROM (
      (SELECT p.id FROM billing.payment p WHERE p.state = 'declined' AND p.method_id IS NOT NULL AND p.cause <> 'history' AND p.id > after ORDER BY p.id LIMIT many)
      UNION (SELECT d.payment_id FROM billing.dispute d WHERE d.state <> 'won' AND d.payment_id > after ORDER BY d.payment_id LIMIT many)) x
    ORDER BY x.id LIMIT many
  ), put AS (
    INSERT INTO billing.unread SELECT p.id FROM ones s JOIN billing.payment p ON p.id = s.id
      WHERE p.cause <> 'history' AND NOT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.payment_id = p.id) AND NOT EXISTS (SELECT 1 FROM billing.unread u WHERE u.payment_id = p.id)
      ON CONFLICT DO NOTHING RETURNING payment_id
  )
  SELECT (SELECT s.id FROM ones s ORDER BY s.id DESC LIMIT 1), ARRAY(SELECT payment_id FROM put ORDER BY payment_id)
$$;
-- Filled after the triggers are there. From then on nobody writes a payment until all of this is saved, and then the triggers see it.
DO $$
DECLARE last uuid := '00000000-0000-0000-0000-000000000000';
BEGIN
  WHILE last IS NOT NULL LOOP
    last := (SELECT m.upto FROM billing.mend_unread(last, 5000) m);
  END LOOP;
END $$;
