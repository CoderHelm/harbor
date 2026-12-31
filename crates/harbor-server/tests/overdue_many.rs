//! What payers have overdue is asked for many at once, in a way that is quick. It has to be what the plain question says.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Days, NaiveDate};
use common::{app, program};
use harbor::billing::debts::overdue_of;
use sqlx::PgPool;
use uuid::Uuid;

/// A thousand payers at five clubs, with bills that are paid, open, credited, in parts or brought over, and sums that are on no bill.
/// The clubs give 3, 0, 3, 14 and 0 days of grace. At the last one another system still takes the payments.
const BOOKS: &str = "
  SELECT setseed(0.42);
  INSERT INTO platform.club (id, name, time_zone, currency, country) SELECT md5('club' || c)::uuid, 'Club ' || c, 'America/New_York', 'USD', 'US' FROM generate_series(0, 4) c;
  SET session_replication_role = replica;
  CREATE TEMP TABLE py AS SELECT n, md5('p' || n)::uuid AS person, md5('a' || n)::uuid AS id, md5('club' || n % 5)::uuid AS club FROM generate_series(1, 1000) n;
  INSERT INTO people.person (id, first_name, last_name, home_club_id) SELECT person, 'Ada', 'Moss' || n, club FROM py;
  INSERT INTO billing.account (id, person_id, club_id, currency, collect) SELECT id, person, club, 'USD', CASE WHEN random() < .8 THEN 'charge' ELSE 'invoice' END FROM py;
  CREATE TEMP TABLE bi AS SELECT gen_random_uuid() AS id, p.id AS account, p.club, (100 + floor(random() * 20000))::bigint AS total, current_date - 120 + floor(random() * 150)::int AS due, random() AS r, random() AS k, row_number() OVER () AS no
    FROM py p, generate_series(1, 14) b WHERE random() < .5;
  INSERT INTO billing.invoice (id, club_id, account_id, kind, number, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, bill_to, bill_from, actor)
    SELECT id, club, account, 'invoice', no, 'INV-', 'USD', total, 0, total, due - 10, due, '{}', '{}', '{}' FROM bi;
  INSERT INTO billing.invoice (id, club_id, account_id, kind, credits_id, number, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on, bill_to, bill_from, actor, reason)
    SELECT gen_random_uuid(), club, account, 'credit_note', id, 1000000 + no, 'CN-', 'USD', c, 0, c, due, due, '{}', '{}', '{}', 'x' FROM (SELECT *, greatest(1, (total * random())::bigint) AS c FROM bi WHERE k < .1) x;
  INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind) SELECT gen_random_uuid(), id, greatest(1, (total * CASE WHEN r < .5 THEN 1 ELSE random() END)::bigint), 'balance' FROM bi WHERE r < .75 AND k >= .1;
  INSERT INTO billing.settlement (id, invoice_id, amount_minor, kind) SELECT gen_random_uuid(), id, CASE WHEN random() < .5 THEN 1 ELSE -1 END * greatest(1, (total * random() * .3)::bigint), 'refund' FROM bi WHERE r BETWEEN .45 AND .6;
  CREATE TEMP TABLE pl AS SELECT gen_random_uuid() AS id, id AS invoice, account, due, 2 + floor(random() * 3)::int AS parts, greatest(5, (total * (.4 + random() * .6))::bigint) AS total FROM bi WHERE random() < .15;
  INSERT INTO billing.installment_plan (id, invoice_id, total_minor, actor) SELECT id, invoice, total, '{}' FROM pl;
  INSERT INTO billing.installment (id, plan_id, position, due_on, amount_minor) SELECT gen_random_uuid(), id, k, due + (k - 1) * 20, CASE WHEN k = parts THEN total - (parts - 1) * (total / parts) ELSE total / parts END FROM pl, generate_series(1, 4) k WHERE k <= parts;
  INSERT INTO billing.old_invoice (id, account_id, issued_on, due_on, amount_minor, open_minor) SELECT gen_random_uuid(), id, current_date - 200, CASE WHEN random() < .8 THEN current_date - 100 + floor(random() * 120)::int END, 9000, floor(random() * 9000)::int
    FROM py, generate_series(1, 3) WHERE random() < .15;
  -- The books: every bill and what was paid, for some also things that no bill has, a return, and a sum that does not match.
  CREATE TEMP TABLE tx AS SELECT gen_random_uuid() AS id, i.account_id, i.club_id, i.issued_on AS day, 'invoice' AS kind, i.id AS source, i.open_minor AS minor FROM billing.invoice_standing i WHERE i.open_minor <> 0
    UNION ALL SELECT gen_random_uuid(), p.id, p.club, current_date - floor(random() * 90)::int, (ARRAY['desk_sale', 'desk_return', 'payment', 'opening', 'write_off', 'overpaid', 'dispute_lost'])[1 + floor(random() * 7)::int], gen_random_uuid(), (random() * 9000 - 3500)::bigint
      FROM py p, generate_series(1, 4) WHERE random() < .3;
  INSERT INTO billing.ledger_txn (id, club_id, kind, source_id) SELECT id, club_id, kind, source FROM tx WHERE minor <> 0;
  INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, actor) SELECT gen_random_uuid(), id, club_id, day, 'receivable', account_id, minor, 'USD', '{}' FROM tx WHERE minor <> 0;
  INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
    SELECT gen_random_uuid(), gen_random_uuid(), a.club_id, current_date - 60, 'receivable', a.id, o.s, 'USD', '{}' FROM billing.account a JOIN (SELECT account_id, sum(open_minor)::bigint s FROM billing.old_invoice GROUP BY 1) o ON o.account_id = a.id WHERE o.s > 0 AND random() < .9;
  INSERT INTO desk.sale (id, club_id, kind, returns_id, currency, net_minor, tax_minor, total_minor, reason, sold_on, actor)
    SELECT source, club_id, 'return', (SELECT s.source FROM tx s WHERE s.account_id = tx.account_id AND s.kind = 'desk_sale' LIMIT 1), 'USD', 100, 0, 100, 'x', current_date, '{}' FROM tx WHERE kind = 'desk_return' AND EXISTS (SELECT 1 FROM tx s WHERE s.account_id = tx.account_id AND s.kind = 'desk_sale');
  INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, is_default) SELECT md5('m' || n)::uuid, id, 'stripe', 'x' || n, CASE WHEN random() < .7 THEN 'card' ELSE 'bank' END, true FROM py WHERE random() < .7;
  INSERT INTO billing.payment (id, club_id, account_id, method_id, how, amount_minor, currency, state, cause, actor) SELECT gen_random_uuid(), club, id, md5('m' || n)::uuid, 'card', 1 + floor(random() * 9000)::int, 'USD', (ARRAY['sent', 'unknown', 'pending', 'declined', 'missed'])[1 + floor(random() * 5)::int], 'run', '{}' FROM py WHERE random() < .25;
  INSERT INTO billing.payment_failure (id, payment_id, account_id, method_id, kind, code, cause, next) SELECT gen_random_uuid(), p.id, p.account_id, p.method_id, CASE WHEN random() < .5 THEN 'refused' ELSE 'news' END, 'x', 'x', CASE WHEN random() < .7 THEN 'person' ELSE 'again' END FROM billing.payment p WHERE random() < .3;
  INSERT INTO billing.debt_case (id, club_id, account_id, state, opened_on, promised_on, promised_minor) SELECT gen_random_uuid(), club, id, CASE WHEN random() < .8 THEN 'open' ELSE 'settled' END, current_date - 30, d, CASE WHEN d IS NOT NULL THEN 100 END FROM (SELECT *, CASE WHEN random() < .5 THEN current_date - 5 + floor(random() * 10)::int END AS d FROM py WHERE random() < .3) x;
  INSERT INTO billing.provider_account (id, club_id, provider, kinds, key_name) SELECT md5('pa' || c)::uuid, md5('club' || c)::uuid, 'stripe', CASE WHEN c = 2 THEN '{card}'::text[] ELSE '{card,bank}'::text[] END, 'k' FROM generate_series(1, 3) c;
  INSERT INTO billing.provider_refusal (id, provider_account_id, said, began_at, ended_at, ended_by) VALUES
    (gen_random_uuid(), md5('pa1')::uuid, 'x', now() - interval '9 days', now() - interval '4 days', '{}'), (gen_random_uuid(), md5('pa2')::uuid, 'x', now() - interval '2 days', NULL, NULL), (gen_random_uuid(), md5('pa3')::uuid, 'x', now() - interval '40 days', now() - interval '1 day', '{}');
  INSERT INTO billing.club_settings (club_id, grace_days) VALUES (md5('club1')::uuid, 0), (md5('club2')::uuid, 3), (md5('club3')::uuid, 14), (md5('club4')::uuid, 0);
  INSERT INTO platform.run_by (id, club_id, area, runner) VALUES (gen_random_uuid(), md5('club4')::uuid, 'payments', 'there');
  DO $$ BEGIN PERFORM billing.mend_open(id) FROM platform.club; END $$;
  RESET session_replication_role;
  ANALYZE;";

/// The same question without anything that is only there to make it quick.
const PLAIN: &str = "
  SELECT a.id AS account_id, v.minor, CASE WHEN billing.is_refused(a.id) OR billing.is_unclear(a.id) THEN 0 ELSE greatest(0, billing.overdue(a.id, billing.late_since(a.id, $2, $3)) - w.minor) END AS late_minor, (SELECT min(x.due_on) FROM (
             SELECT coalesce(t.due_on, i.due_on) AS due_on FROM billing.invoice_standing i LEFT JOIN billing.installment_plan p ON p.invoice_id = i.id
             LEFT JOIN LATERAL (SELECT n.due_on FROM (SELECT due_on, sum(amount_minor) OVER (ORDER BY position) AS through FROM billing.installment WHERE plan_id = p.id) n
               WHERE n.through > p.total_minor - i.open_minor ORDER BY n.through LIMIT 1) t ON true
             WHERE i.account_id = a.id AND i.open_minor > 0 AND billing.late(i.id, $2) > 0
             UNION ALL SELECT due_on FROM billing.old_invoice WHERE account_id = a.id AND open_minor > 0 AND due_on < $2
             UNION ALL SELECT p.day FROM billing.without_bill(a.id) w, billing.put_on(a.id, w) p WHERE w > 0 AND p.day < $2) x) AS since
         FROM billing.account a
         CROSS JOIN LATERAL (SELECT coalesce(sum(amount_minor), 0)::bigint AS minor FROM billing.payment WHERE account_id = a.id AND state IN ('sent', 'unknown', 'pending')) w
         CROSS JOIN LATERAL (SELECT billing.overdue(a.id, $2) - w.minor AS minor) v
         WHERE a.id = ANY($1) AND v.minor > 0 AND platform.may_charge(a.club_id, a.person_id)
           AND NOT EXISTS (SELECT 1 FROM billing.debt_case d WHERE d.account_id = a.id AND d.state = 'open' AND d.promised_on >= $2)";

type Row = (Uuid, i64, i64, Option<NaiveDate>);

#[sqlx::test]
async fn many_payers_at_once_owe_what_the_plain_question_says(pool: PgPool) {
    let app = app(pool);
    sqlx::raw_sql(BOOKS).execute(&app.pool).await.unwrap();
    let mut db = program(&app).await.pool.acquire().await.unwrap();
    let today: NaiveDate = sqlx::query_scalar("SELECT current_date").fetch_one(&mut *db).await.unwrap();
    for (n, grace) in [3, 0, 3, 14, 0].into_iter().enumerate() {
        let (club, accounts): (Uuid, Vec<Uuid>) =
            sqlx::query_as("SELECT club_id, array_agg(id) FROM billing.account WHERE club_id = md5('club' || $1)::uuid GROUP BY club_id")
                .bind(n.to_string())
                .fetch_one(&mut *db)
                .await
                .unwrap();
        for back in [90, 60, 20, 3, 0] {
            let day = today - Days::new(back);
            let mut said: Vec<Row> =
                overdue_of(&mut db, club, &accounts, day).await.unwrap().into_iter().map(|o| (o.account_id, o.minor, o.late_minor, o.since)).collect();
            let mut plain: Vec<Row> = sqlx::query_as(PLAIN).bind(&accounts).bind(day).bind(grace).fetch_all(&mut *db).await.unwrap();
            said.sort();
            plain.sort();
            assert_eq!(said, plain, "club {n}, {back} days ago");
            let owes: i64 = sqlx::query_scalar("SELECT count(*) FROM unnest($1) a WHERE billing.overdue(a, $2) > 0")
                .bind(&accounts)
                .bind(day)
                .fetch_one(&mut *db)
                .await
                .unwrap();
            assert!(owes > 0, "nobody to compare at club {n}, {back} days ago");
            assert_eq!(said.is_empty(), n == 4, "club {n}, {back} days ago");
        }
    }
}
