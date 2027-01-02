-- The domains a club sends email from, as Harbor sets them up in Amazon SES. The function outside the network asks AWS,
-- and what it found last is here. No key and no password is in it.
CREATE TABLE messages.sending_domain (
  id          uuid PRIMARY KEY,
  domain      text NOT NULL UNIQUE CHECK (domain = lower(domain) AND domain LIKE '%.%'),
  -- the question to AWS that has no answer yet
  asked       uuid,
  asked_at    timestamptz,
  -- what AWS said last, and when it was asked
  found       jsonb,
  checked_at  timestamptz,
  -- which of the records the domain has, by their names
  seen        jsonb NOT NULL DEFAULT '{}',
  seen_at     timestamptz,
  created_at  timestamptz NOT NULL DEFAULT now()
);
