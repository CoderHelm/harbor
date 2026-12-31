-- Payment work that was given up and that Harbor sends back by itself, as it was found at the last look. A line for each
-- account and reason, so that a thousand notices that wait for the same thing are one.

CREATE TABLE billing.waiting_work (
  provider_account_id uuid NOT NULL REFERENCES billing.provider_account (id),
  -- signature: notices that do not fit the key. full: so many of them that no more are kept. unread: notices the provider would not say more about. unwritten: answers that could not be saved
  cause               text NOT NULL CHECK (cause IN ('signature', 'full', 'unread', 'unwritten')),
  pieces              bigint NOT NULL CHECK (pieces > 0),
  -- when the oldest of them came
  since               timestamptz NOT NULL,
  next_at             timestamptz,
  PRIMARY KEY (provider_account_id, cause)
);
