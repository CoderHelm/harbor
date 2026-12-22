-- What the pretend provider signs its notices with. Each account gets one of its own when it is made, and so
-- does each one that is there already. It is read only to sign or check a notice, and never shown.
ALTER TABLE billing.provider_account
  ADD COLUMN pretend_key text NOT NULL DEFAULT replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', '') CHECK (length(pretend_key) >= 32);
