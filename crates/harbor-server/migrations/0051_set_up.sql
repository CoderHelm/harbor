-- Steps of setting Harbor up that somebody left for later. What is done is never written down: it is looked up each time.
CREATE TABLE platform.setup_later (
  step   text PRIMARY KEY,
  later  boolean NOT NULL,
  by     jsonb NOT NULL,
  at     timestamptz NOT NULL DEFAULT now()
);
-- The guide asks for the last answer of every provider account.
CREATE INDEX provider_ask_answered ON billing.provider_ask (provider_account_id, answered_at DESC) WHERE answered_at IS NOT NULL;
