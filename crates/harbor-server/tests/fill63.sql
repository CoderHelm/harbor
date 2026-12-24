-- $1 payers, 1 in 16 owes
SET session_replication_role = replica;
INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT md5('c' || i)::uuid, 'Club ' || i, 'America/New_York', 'USD', 'US' FROM generate_series(0, 249) i;
INSERT INTO billing.debt_step (id, club_id, after_days, action, message) SELECT md5('s' || i || d)::uuid, md5('c' || i)::uuid, d, CASE d WHEN 0 THEN 'message' WHEN 3 THEN 'retry' WHEN 7 THEN 'retry' WHEN 14 THEN 'block' ELSE 'person' END, CASE d WHEN 0 THEN 'Payment did not work' END FROM generate_series(0, 249) i, unnest(ARRAY[0, 3, 7, 14, 21]) d;
UPDATE billing.debt_step SET set_at = now() - interval '1 year';
INSERT INTO billing.provider_account (id, club_id, provider, key_name, settings) SELECT md5('v' || i)::uuid, md5('c' || i)::uuid, 'demo', 'demo', '{"merchant_account":"demo"}' FROM generate_series(0, 249) i;
INSERT INTO people.person (id, first_name, last_name) SELECT md5('p' || i)::uuid, 'Person', 'Number' || i FROM generate_series(1, PAYERS) i;
INSERT INTO billing.account (id, club_id, currency, person_id) SELECT md5('a' || i)::uuid, md5('c' || i % 250)::uuid, 'USD', md5('p' || i)::uuid FROM generate_series(1, PAYERS) i;
INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, is_default, expires_on, merchant_account) SELECT md5('m' || i)::uuid, md5('a' || i)::uuid, 'demo', 'tok_' || i, 'card', 'Visa 4242', true, current_date + (i % 700) - 50, 'demo' FROM generate_series(1, PAYERS) i WHERE i % 23 <> 0;
INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, club_id, amount_minor, currency, actor)
  SELECT gen_random_uuid(), gen_random_uuid(), current_date - n * 30, 'receivable', md5('a' || i)::uuid, md5('c' || i % 250)::uuid, x * 12900, 'USD', '{}' FROM generate_series(1, PAYERS) i, generate_series(0, 5) n, (VALUES (1), (-1)) s (x) WHERE NOT (n = 0 AND x = -1 AND i % 16 = 0);
INSERT INTO billing.invoice (id, club_id, account_id, number, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, bill_to, bill_from, actor)
  SELECT md5('i' || i)::uuid, md5('c' || i % 250)::uuid, md5('a' || i)::uuid, i, 'T', 'USD', 12900, 0, 12900, current_date - i % 60, current_date - i % 60, '{}', '{}', '{}' FROM generate_series(16, PAYERS, 16) i;
INSERT INTO billing.debt_case (id, club_id, account_id, opened_on, created_at, promised_on, promised_minor, promises_broken) SELECT md5('d' || i)::uuid, md5('c' || i % 250)::uuid, md5('a' || i)::uuid, current_date - i % 60, now() - (i % 60) * interval '1 day', CASE WHEN i % 7 = 0 THEN current_date + 5 END, CASE WHEN i % 7 = 0 THEN 12900 END, (i % 11 = 0)::int FROM generate_series(16, PAYERS, 16) i;
INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, currency, state, cause, actor, method_id, tried_on, created_at) SELECT md5('y' || i || n)::uuid, md5('c' || i % 250)::uuid, md5('a' || i)::uuid, 'card', 12900, 'USD', 'declined', 'run', '{}', md5('m' || i)::uuid, current_date - i % 60 + n, now() - (i % 60 - n) * interval '1 day' FROM generate_series(16, PAYERS, 16) i, generate_series(0, 2) n WHERE i % 23 <> 0 AND n <= i % 60;
INSERT INTO billing.payment_failure (id, payment_id, account_id, method_id, kind, code, cause, next, created_at) SELECT gen_random_uuid(), p.id, p.account_id, p.method_id, 'declined', 'no_money', 'no_money', CASE WHEN get_byte(uuid_send(p.id), 3) < 6 THEN 'rest' ELSE 'again' END, p.created_at FROM billing.payment p;
SET session_replication_role = origin;
ANALYZE;
