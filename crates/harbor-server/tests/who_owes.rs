//! The list of who owes reads rows that are kept ready. They have to say what the ledger and the rules say, always.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use billing_help::{dispute, world};
use common::{Client, app, with_person};
use harbor::billing::debts;
use harbor::{app::App, demo};
use serde_json::json;
use sqlx::{AssertSqlSafe, PgPool, Row};
use tracing::field::Field;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};
use uuid::Uuid;

/// Everyone who owes, asked of the ledger, and of the rules for every single one.
const ASKED: &str = "SELECT * FROM (
  SELECT d.id, a.club_id, a.id AS account_id, a.person_id, a.company_id, a.currency::text AS currency, o.open_minor, d.opened_on, d.promised_on, a.blocked_since,
    coalesce((SELECT p.first_name || ' ' || p.last_name FROM people.person p WHERE p.id = a.person_id), (SELECT k.name FROM people.company k WHERE k.id = a.company_id)) AS payer,
    m.label AS method, coalesce(m.expires_on < (now() AT TIME ZONE c.time_zone)::date, false) AS method_expired, d.id IS NOT NULL AND billing.needs_person(d) AS needs_person,
    (SELECT w.id FROM billing.write_off w WHERE w.case_id = d.id AND w.state = 'asked') AS write_off,
    (SELECT CASE WHEN EXISTS (SELECT 1 FROM billing.dispute b WHERE b.payment_id = p.id AND b.state = 'lost') THEN 'returned' ELSE p.state END
       FROM billing.payment p WHERE p.account_id = a.id AND p.how IN ('card', 'bank') AND p.cause <> 'history' ORDER BY p.id DESC LIMIT 1) AS last_state
  FROM billing.account a JOIN platform.club c ON c.id = a.club_id
    JOIN (SELECT account_id, sum(amount_minor)::bigint AS open_minor FROM billing.ledger_entry WHERE ledger_code = 'receivable' GROUP BY account_id HAVING sum(amount_minor) > 0) o ON o.account_id = a.id
    LEFT JOIN billing.debt_case d ON d.account_id = a.id AND d.state = 'open'
    LEFT JOIN billing.payment_method m ON m.account_id = a.id AND m.is_default AND m.ended_at IS NULL) x";
const ORDERS: [(&str, &str); 4] = [
    (
        "first",
        "write_off IS NOT NULL DESC, needs_person DESC, id IS NOT NULL DESC, promised_on IS NULL DESC, (method IS NULL OR method_expired) DESC, open_minor DESC, opened_on",
    ),
    ("amount", "open_minor DESC, opened_on"),
    ("oldest", "opened_on NULLS LAST, open_minor DESC"),
    ("name", "lower(payer)"),
];
const FILTERS: [(&str, &str); 7] = [
    ("", "true"),
    ("person", "needs_person"),
    ("promised", "promised_on IS NOT NULL"),
    ("no_method", "id IS NOT NULL AND (method IS NULL OR method_expired)"),
    ("declined", "id IS NOT NULL AND last_state = 'declined'"),
    ("blocked", "id IS NOT NULL AND blocked_since IS NOT NULL"),
    ("write_off", "write_off IS NOT NULL"),
];

async fn filled(pool: &PgPool) -> (App, Client) {
    let app = app(pool.clone());
    let done = Box::pin(demo::clubs(&app, 1_200, false, true)).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    let client = with_person(&app, &["billing.read"]).await;
    (app, client)
}

/// Compares the list with the ledger and the rules, payer by payer. Returns who needs a person.
async fn same(pool: &PgPool, client: &Client, orders: &[(&str, &str)]) -> BTreeSet<Uuid> {
    let mut needs = BTreeSet::new();
    let club: Uuid =
        sqlx::query_scalar("SELECT club_id FROM billing.debt_case GROUP BY club_id ORDER BY count(*) DESC, club_id LIMIT 1").fetch_one(pool).await.unwrap();
    for (sort, order) in orders {
        for (filter, only) in FILTERS {
            for (more, and) in [
                (String::new(), "true".into()),
                (format!("&club_id={club}"), format!("club_id = '{club}'")),
                ("&search=AR".into(), "lower(payer) LIKE '%ar%'".into()),
            ] {
                let what = format!("sort={sort}&filter={filter}{more}");
                let sql = format!("{ASKED} WHERE {only} AND {and} ORDER BY {order}, account_id");
                let asked = sqlx::query(AssertSqlSafe(sql)).fetch_all(pool).await.unwrap();
                let (mut listed, mut page) = (Vec::new(), serde_json::Value::Null);
                while listed.is_empty() || listed.len() < asked.len() {
                    page = client.get(&format!("/v1/billing/debts?limit=200&offset={}&{what}", listed.len())).await.body;
                    let rows = page["debts"].as_array().unwrap_or_else(|| panic!("{what}: {page}"));
                    listed.extend(rows.iter().cloned());
                    if rows.is_empty() {
                        break;
                    }
                }
                assert_eq!(listed.len(), asked.len(), "{what}");
                let mut sums = std::collections::BTreeMap::<String, i64>::new();
                for (l, a) in listed.iter().zip(&asked) {
                    let account: Uuid = a.get("account_id");
                    assert_eq!(l["account_id"], account.to_string(), "{what}");
                    assert_eq!(l["open_minor"], a.get::<i64, _>("open_minor"), "{what}");
                    assert_eq!(l["needs_person"], a.get::<bool, _>("needs_person"), "{what}");
                    assert_eq!(l["last_state"].as_str(), a.get::<Option<&str>, _>("last_state"), "{what}");
                    assert_eq!(l["method_expired"], a.get::<bool, _>("method_expired"), "{what}");
                    *sums.entry(a.get("currency")).or_default() += a.get::<i64, _>("open_minor");
                    if a.get("needs_person") {
                        needs.insert(account);
                    }
                }
                let different = |column: &str| asked.iter().filter_map(|a| a.get::<Option<Uuid>, _>(column)).collect::<BTreeSet<_>>().len();
                assert_eq!(
                    (page["count"].as_u64(), page["people"].as_u64(), page["companies"].as_u64()),
                    (Some(asked.len() as u64), Some(different("person_id") as u64), Some(different("company_id") as u64)),
                    "{what}"
                );
                let total: Vec<_> =
                    sums.into_iter().map(|(currency, amount_minor)| serde_json::json!({ "currency": currency, "amount_minor": amount_minor })).collect();
                assert_eq!(page["total"], serde_json::Value::Array(total), "{what}");
            }
        }
    }
    needs
}

/// The names of the alarms in the log.
#[derive(Clone, Default)]
struct Alarms(Arc<Mutex<Vec<String>>>);

impl<S: tracing::Subscriber> Layer<S> for Alarms {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        event.record(&mut |field: &Field, value: &dyn Debug| {
            if field.name() == "alarm" {
                self.0.lock().unwrap().push(format!("{value:?}").trim_matches('"').to_string());
            }
        });
    }
}

/// How many clubs the list is about, for how many it is up to date, and whether new rules are the reason.
async fn clubs(client: &Client) -> (i64, i64, bool) {
    let page = client.get("/v1/billing/debts?limit=1").await.body;
    (page["clubs"].as_i64().unwrap(), page["clubs_up_to_date"].as_i64().unwrap(), page["new_rules"].as_bool().unwrap())
}

async fn off(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM platform.club c, billing.owing_off(c.id)").fetch_one(pool).await.unwrap()
}

/// For how many payers something else is kept than is worked out from their bills.
async fn days_off(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM platform.club c, billing.falls_due_off(c.id)").fetch_one(pool).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_list_is_what_the_ledger_and_the_rules_say_for_every_payer(pool: PgPool) {
    let (app, client) = filled(&pool).await;
    assert_eq!(off(&pool).await, 0);
    assert!(!same(&pool, &client, &ORDERS).await.is_empty(), "the demo has somebody to call");

    // Rows made by the step itself, as in a server that is updated, say the same.
    sqlx::query("TRUNCATE billing.owing").execute(&pool).await.unwrap();
    let step = include_str!("../migrations/0063_who_owes.sql");
    let fill = &step[step.find("INSERT INTO billing.owing (account_id, club_id, currency, person_id").unwrap()..];
    sqlx::raw_sql(AssertSqlSafe(fill.to_string())).execute(&pool).await.unwrap();
    assert_eq!(off(&pool).await, 0);
    // Who needs a person is worked out by the regular work, and the list says for how many clubs that is done.
    let begun = clubs(&client).await;
    assert!(begun.1 < begun.0 && begun.2, "{begun:?}");
    debts::refresh(&app).await.unwrap();
    assert_eq!(off(&pool).await, 0);
    assert_eq!(clubs(&client).await, (begun.0, begun.0, false));
    same(&pool, &client, &ORDERS).await;

    // A new name counts at once.
    let renamed = "UPDATE people.person SET last_name = 'Zzyx' WHERE id = (SELECT person_id FROM billing.owing WHERE open_minor > 0 AND person_id IS NOT NULL ORDER BY account_id LIMIT 1)";
    sqlx::query(renamed).execute(&pool).await.unwrap();
    assert_eq!(off(&pool).await, 0);
    assert_eq!(client.get("/v1/billing/debts?search=zzyx").await.body["people"], 1);

    // After new rules the list shows what was kept, says so, and does not work anything out while somebody waits.
    let person = async || client.get("/v1/billing/debts?filter=person&limit=1").await.body["count"].as_i64().unwrap();
    let before = person().await;
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&pool).await.unwrap();
    assert_eq!(person().await, before);
    let behind_now = clubs(&client).await;
    assert!(behind_now.1 < behind_now.0 && behind_now.2, "{behind_now:?}");
    debts::refresh(&app).await.unwrap();
    assert!(person().await > before, "without a provider nobody can be charged, so more of them need somebody");
    assert_eq!(clubs(&client).await, (begun.0, begun.0, false));
    let behind = "SELECT count(*) FROM billing.owing a JOIN billing.owing_rules r ON r.club_id = a.club_id JOIN billing.debt_case d ON d.account_id = a.account_id AND d.state = 'open' WHERE a.rules <> r.number";
    assert_eq!(sqlx::query_scalar::<_, i64>(behind).fetch_one(&pool).await.unwrap(), 0);
    same(&pool, &client, &ORDERS[..1]).await;

    // Whatever makes a row wrong, the daily work finds it. It is about somebody who owes nothing, since a step that is due would put it right on its way.
    let club: Uuid = sqlx::query_scalar("INSERT INTO billing.owing (account_id, club_id, currency, person_id, open_minor, rules) SELECT a.id, a.club_id, a.currency, a.person_id, 1, r.number FROM billing.account a JOIN billing.owing_rules r ON r.club_id = a.club_id
        WHERE NOT EXISTS (SELECT 1 FROM billing.owing WHERE account_id = a.id) ORDER BY a.id LIMIT 1 RETURNING club_id")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(off(&pool).await, 1);
    // A line of the log with `alarm` is what alarms listen for. There is one for the wrong row, and none when all is right.
    let heard = Alarms::default();
    let listening = tracing::subscriber::set_default(tracing_subscriber::registry().with(heard.clone()));
    debts::daily(&app, club).await.unwrap();
    assert_eq!(off(&pool).await, 0);
    debts::daily(&app, club).await.unwrap();
    drop(listening);
    assert_eq!(*heard.0.lock().unwrap(), ["who_owes"]);
}

/// Lets the last declined card of up to eight payers rest who owe something and need nobody today. Returns the payers.
const REST: &str = "WITH able AS (SELECT DISTINCT ON (d.account_id) d.account_id, f.id FROM billing.debt_case d JOIN billing.owing o ON o.account_id = d.account_id AND o.open_minor > 0
      JOIN billing.account a ON a.id = d.account_id AND a.collect = 'charge' JOIN billing.payment_method m ON m.account_id = d.account_id AND m.kind = 'card' AND m.is_default AND m.ended_at IS NULL
      JOIN billing.payment_failure f ON f.method_id = m.id AND f.account_id = d.account_id
    WHERE d.state = 'open' AND d.promised_on IS NULL AND NOT billing.needs_person(d)
      AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = d.account_id AND p.state IN ('sent', 'unknown', 'pending')) ORDER BY d.account_id, f.id DESC),
    picked AS (SELECT id, row_number() OVER (ORDER BY id) AS nr FROM able ORDER BY id LIMIT 8)
  UPDATE billing.payment_failure f SET next = 'rest', lifted_at = NULL, lifted_by = NULL, created_at = now() - s.nr * interval '3 days' FROM picked s WHERE s.id = f.id RETURNING f.account_id";

/// Everything that has a time is put one day back and nothing else happens, as when a day passes without a change.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_pass_without_a_change_change_the_list_as_the_rules_do(pool: PgPool) {
    let (app, client) = filled(&pool).await;
    // Cards that rest for 30 days, from different days on, and one that can be used until today. The payers need nobody but for the rest, so
    // each of them leaves the list on another day.
    let picked: Vec<Uuid> = sqlx::query_scalar(REST).fetch_all(&pool).await.unwrap();
    assert!(picked.len() > 2, "{} cards rest", picked.len());
    let card = "UPDATE billing.payment_method SET expires_on = platform.today(NULL) WHERE id = (SELECT m.id FROM billing.payment_method m JOIN billing.owing o ON o.account_id = m.account_id AND o.open_minor > 0 WHERE m.is_default AND m.ended_at IS NULL ORDER BY m.id LIMIT 1)";
    assert_eq!(sqlx::query(card).execute(&pool).await.unwrap().rows_affected(), 1);

    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT table_name::text, string_agg(format('%1$I = %1$I - interval ''1 day''', column_name), ', ') FROM information_schema.columns
         WHERE table_schema = 'billing' AND table_name IN ('payment', 'payment_failure', 'payment_method', 'dispute', 'debt_case', 'debt_step', 'old_payment', 'owing') AND data_type IN ('date', 'timestamp with time zone') GROUP BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(columns.len(), 8);
    let mut needs = same(&pool, &client, &ORDERS[..1]).await;
    assert!(picked.iter().all(|p| needs.contains(p)), "a card that rests needs somebody");
    let mut seen = BTreeSet::from([needs.clone()]);
    for _ in 0..32 {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
        for (table, back) in &columns {
            sqlx::query(AssertSqlSafe(format!("UPDATE billing.{table} SET {back}"))).execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
        debts::refresh(&app).await.unwrap();
        needs = same(&pool, &client, &ORDERS[..1]).await;
        seen.insert(needs.clone());
        assert_eq!(off(&pool).await, 0);
    }
    assert!(!picked.iter().any(|p| needs.contains(p)), "a rest that is over needs nobody");
    assert!(seen.len() > 2, "nothing changed with the days, so this shows nothing");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn of_two_changes_at_once_the_later_one_sees_both(pool: PgPool) {
    let (_, client) = filled(&pool).await;
    let payer: Uuid = sqlx::query_scalar("SELECT o.account_id FROM billing.owing o JOIN billing.debt_case d ON d.account_id = o.account_id AND d.state = 'open' JOIN billing.payment_method m ON m.account_id = o.account_id AND m.is_default AND m.ended_at IS NULL WHERE d.promised_on IS NULL AND o.open_minor > 0 ORDER BY 1 LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let mut one = pool.begin().await.unwrap();
    sqlx::query("UPDATE billing.payment_method SET is_default = false WHERE account_id = $1").bind(payer).execute(&mut *one).await.unwrap();
    let other = tokio::spawn({
        let pool = pool.clone();
        async move {
            sqlx::query(
                "UPDATE billing.debt_case SET promised_on = opened_on + 60, promised_minor = 100, promises_broken = 1 WHERE account_id = $1 AND state = 'open'",
            )
            .bind(payer)
            .execute(&pool)
            .await
            .unwrap()
        }
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!other.is_finished(), "it waits for the first");
    one.commit().await.unwrap();
    other.await.unwrap();
    assert_eq!(off(&pool).await, 0);
    same(&pool, &client, &ORDERS[..1]).await;
}

/// The rules read more tables one day, and then the rows have to follow those as well.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_table_the_rules_read_renews_the_rows(pool: PgPool) {
    let named = "SELECT DISTINCT t[1] FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace, regexp_matches(p.prosrc, '((?:billing|platform|memberships|people|catalog)\\.[a-z_]+)', 'g') t WHERE n.nspname || '.' || p.proname = $1";
    let (mut open, mut read) = (vec!["billing.owing_now".to_string()], BTreeSet::new());
    while let Some(name) = open.pop() {
        if read.insert(name.clone()) {
            open.extend(sqlx::query_scalar::<_, String>(named).bind(&name).fetch_all(&pool).await.unwrap());
            let view: Option<String> = sqlx::query_scalar("SELECT pg_get_viewdef(c.oid) FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'v' AND n.nspname || '.' || c.relname = $1")
                .bind(&name)
                .fetch_optional(&pool)
                .await
                .unwrap();
            if let Some(view) = view {
                let inside: Vec<String> =
                    sqlx::query_scalar("SELECT DISTINCT t[1] FROM regexp_matches($1, '((?:billing|platform|memberships)\\.[a-z_]+)', 'g') t")
                        .bind(view)
                        .fetch_all(&pool)
                        .await
                        .unwrap();
                open.extend(inside);
            }
        }
    }
    let without: Vec<String> = sqlx::query_scalar(
        "SELECT n.nspname || '.' || c.relname FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE c.relkind = 'r' AND n.nspname || '.' || c.relname = ANY($1)
           AND NOT EXISTS (SELECT 1 FROM pg_trigger t WHERE t.tgrelid = c.oid AND t.tgname LIKE 'owing%') ORDER BY 1",
    )
    .bind(read.into_iter().collect::<Vec<_>>())
    .fetch_all(&pool)
    .await
    .unwrap();
    // The number of the rules itself, what is read only about a payment another system took, and the failures nobody has read. Such a payer is worked
    // out again each time the regular work goes round, and that list is filled by the payment or the dispute before the row is renewed.
    let known = [
        "billing.billed_days",
        "billing.owing_rules",
        "billing.refund",
        "billing.unread",
        "memberships.membership",
        "platform.import_batch",
        "platform.import_record",
        "platform.person_here",
        "platform.run_by",
    ];
    assert_eq!(without, known);
}

/// Until somebody has read why a payment was taken back, its card is not charged, and the row says so at once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_failure_nobody_has_read_yet_shows_in_the_row(pool: PgPool) {
    let (app, _) = filled(&pool).await;
    // What was brought along is owed for longer than the days of grace.
    let long_ago = "SET session_replication_role = replica;
        UPDATE billing.ledger_entry SET entry_date = entry_date - 40 WHERE account_id IN (SELECT account_id FROM billing.owing WHERE open_minor > 0 AND billing.without_bill(account_id) > 0);
        SET session_replication_role = origin;";
    sqlx::raw_sql(long_ago).execute(&pool).await.unwrap();
    for club in sqlx::query_scalar::<_, Uuid>("SELECT id FROM platform.club ORDER BY id").fetch_all(&pool).await.unwrap() {
        debts::daily(&app, club).await.unwrap();
    }
    let taken_back = "INSERT INTO billing.dispute (id, payment_id, provider_ref, amount_minor, state)
        SELECT DISTINCT ON (o.account_id) gen_random_uuid(), p.id, 'dp_' || p.id, p.taken_minor, 'lost'
        FROM billing.owing o JOIN billing.debt_case d ON d.account_id = o.account_id AND d.state = 'open' AND d.promised_on IS NULL
          JOIN billing.payment_method m ON m.account_id = o.account_id AND m.is_default AND m.ended_at IS NULL
          JOIN billing.payment p ON p.method_id = m.id AND p.state = 'paid' AND p.cause <> 'history'
        WHERE NOT o.needs_person AND NOT EXISTS (SELECT 1 FROM billing.payment_failure f WHERE f.payment_id = p.id) RETURNING payment_id";
    let ids: Vec<Uuid> = sqlx::query_scalar(taken_back).fetch_all(&pool).await.unwrap();
    assert!(!ids.is_empty(), "nobody owes who could be charged");
    let unread: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.unread WHERE payment_id = ANY($1)").bind(&ids).fetch_one(&pool).await.unwrap();
    assert_eq!(unread, ids.len() as i64);
    let needs = "SELECT count(*) FROM billing.owing o JOIN billing.payment p ON p.account_id = o.account_id WHERE p.id = ANY($1) AND o.needs_person";
    let needs: i64 = sqlx::query_scalar(needs).bind(&ids).fetch_one(&pool).await.unwrap();
    assert!(needs > 0, "no row was renewed");
    assert_eq!(off(&pool).await, 0);
}

/// What is posted is added to the kept sum and not summed up again, so several payers in one posting, and a payer
/// without a row, have to come out right too.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn postings_for_many_at_once_reach_each_of_them(pool: PgPool) {
    filled(&pool).await;
    let gone: Uuid = sqlx::query_scalar("DELETE FROM billing.owing WHERE account_id = (SELECT account_id FROM billing.owing WHERE open_minor > 0 ORDER BY account_id LIMIT 1) RETURNING account_id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let sums = "SELECT coalesce(sum(open_minor), 0)::bigint FROM billing.owing";
    let owed: i64 =
        sqlx::query_scalar("SELECT coalesce(sum(amount_minor), 0)::bigint FROM billing.ledger_entry WHERE account_id = $1 AND ledger_code = 'receivable'")
            .bind(gone)
            .fetch_one(&pool)
            .await
            .unwrap();
    let before: i64 = sqlx::query_scalar(sums).fetch_one(&pool).await.unwrap();
    // Two lines for each payer, one line of the club beside each, and all of it in one statement.
    let post = "INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
        SELECT gen_random_uuid(), a.id, a.club_id, platform.today(a.club_id), v.code, CASE v.code WHEN 'receivable' THEN a.id END, v.minor, a.currency, '{}'
        FROM billing.account a, (VALUES ('receivable', 700), ('receivable', -200), ('income', -500)) v (code, minor)";
    let mut tx = pool.begin().await.unwrap();
    sqlx::query(post).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(off(&pool).await, 0);
    let payers: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.account").fetch_one(&pool).await.unwrap();
    assert!(payers > 2);
    let after: i64 = sqlx::query_scalar(sums).fetch_one(&pool).await.unwrap();
    assert_eq!(after, before + owed + 500 * payers);
}

/// Whom Harbor charges is asked of the ledger and of the rules. A kept row that is wrong changes nothing about it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_charged_or_left_out_because_of_a_kept_row(pool: PgPool) {
    let w = world(app(pool.clone()), &["good", "good", "declined"]).await;
    // The bank takes a payment of the second one back, so nothing more is taken from that card.
    w.done("POST", "/v1/payments", json!({ "account_id": w.accounts[1], "amount_minor": 5_000, "how": "stored", "more_than_owed": true })).await;
    let payment = w.last(1).await.0;
    assert_eq!(w.notice(dispute(payment, 5_000, "open"), "taken_back").await, StatusCode::OK);
    let taken = w.provider_took().await;

    // From here on nothing keeps the rows, and each says the opposite: the first and the third owe nothing and wait for a
    // person, and the second is ready to be charged.
    let still = "DO $$ DECLARE t record; BEGIN FOR t IN SELECT tgrelid::regclass AS name, tgname FROM pg_trigger WHERE tgname LIKE 'owing%' LOOP EXECUTE format('ALTER TABLE %s DISABLE TRIGGER %I', t.name, t.tgname); END LOOP; END $$";
    sqlx::raw_sql(still).execute(&pool).await.unwrap();
    let wrong = "INSERT INTO billing.owing (account_id, club_id, currency, open_minor, method_until, declined, needs_person, rules)
        SELECT a.id, a.club_id, a.currency, 0, CASE WHEN a.id = $1 THEN date 'infinity' END, a.id <> $1, a.id <> $1, 0 FROM billing.account a
        ON CONFLICT (account_id) DO UPDATE SET open_minor = 0, method_until = excluded.method_until, declined = excluded.declined, needs_person = excluded.needs_person, sure_until = 'infinity'";
    assert_eq!(sqlx::query(wrong).bind(w.accounts[1]).execute(&pool).await.unwrap().rows_affected(), 3);

    w.billed().await;
    let asked = "SELECT account_id, state FROM billing.payment WHERE cause = 'run' ORDER BY state";
    let asked: Vec<(Uuid, String)> = sqlx::query_as(asked).fetch_all(&pool).await.unwrap();
    assert_eq!(asked, [(w.accounts[2], "declined".to_string()), (w.accounts[0], "paid".to_string())]);
    assert_eq!(w.provider_took().await, taken + 12_900);
    assert_eq!((w.owes(0).await, w.owes(2).await), (0, 12_900));
}

/// The days that are over, added up, are what the rule says of each payer: today, on the days around every day that counts, and long after.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_kept_by_the_day_is_what_the_rule_says_on_every_day(pool: PgPool) {
    let (app, _) = filled(&pool).await;
    assert_eq!(days_off(&pool).await, 0);
    // As after an update, when nothing is written yet: the regular work writes it club by club, and that is nothing to be told about.
    sqlx::raw_sql("TRUNCATE billing.falls_due, billing.falls_due_kept").execute(&pool).await.unwrap();
    let heard = Alarms::default();
    let listening = tracing::subscriber::set_default(tracing_subscriber::registry().with(heard.clone()));
    debts::refresh(&common::program(&app).await).await.unwrap();
    drop(listening);
    assert_eq!(*heard.0.lock().unwrap(), Vec::<String>::new());
    assert_eq!(days_off(&pool).await, 0);
    let kept: (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM billing.falls_due_kept), (SELECT count(*) FROM platform.club)").fetch_one(&pool).await.unwrap();
    assert_eq!(kept.0, kept.1);
    // Whatever somebody can owe: parts of a bill, bills of the system before with and without a day, money given back, and credit.
    let mixed = "SET session_replication_role = replica;
        CREATE TABLE owes AS SELECT account_id, club_id, currency, row_number() OVER (ORDER BY account_id) % 9 AS k FROM billing.owing WHERE open_minor > 0;
        CREATE TABLE parts AS SELECT gen_random_uuid() AS id, i.id AS invoice, i.open_minor + 500 AS total FROM (SELECT DISTINCT ON (account_id) id, account_id, open_minor FROM billing.invoice_standing
          WHERE open_minor > 100 AND account_id IN (SELECT account_id FROM owes WHERE k IN (1, 2)) AND NOT EXISTS (SELECT 1 FROM billing.installment_plan p WHERE p.invoice_id = invoice_standing.id) ORDER BY account_id, id) i;
        INSERT INTO billing.installment_plan (id, invoice_id, total_minor, actor) SELECT id, invoice, total, '{}' FROM parts;
        INSERT INTO billing.installment (id, plan_id, position, due_on, amount_minor) SELECT gen_random_uuid(), id, n, current_date - 45 + n * 30, CASE WHEN n < 3 THEN total / 3 ELSE total - 2 * (total / 3) END FROM parts, generate_series(1, 3) n;
        INSERT INTO billing.old_invoice (id, account_id, issued_on, due_on, amount_minor, open_minor)
          SELECT gen_random_uuid(), account_id, current_date - 60, CASE WHEN n < 3 THEN current_date - 40 + n * 25 END, 3000, 700 * n FROM owes, generate_series(1, 3) n WHERE k IN (2, 3, 4);
        CREATE TABLE more AS SELECT gen_random_uuid() AS id, o.*, CASE WHEN k = 6 THEN 'refund' WHEN k > 6 THEN 'payment' ELSE 'desk_sale' END AS kind, CASE WHEN k = 6 THEN 900 WHEN k > 6 THEN -1100 ELSE 1500 * k - 2500 END AS minor FROM owes o WHERE k > 2;
        INSERT INTO billing.ledger_txn (id, club_id, kind, source_id) SELECT id, club_id, kind, id FROM more;
        INSERT INTO billing.ledger_entry (id, txn_id, club_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
          SELECT gen_random_uuid(), id, club_id, current_date - 4 * k::int + 16, 'receivable', account_id, minor, currency, '{}' FROM more;
        SET session_replication_role = origin;
        SELECT billing.keep_owing(array_agg(id)) FROM billing.account; SELECT billing.unpaid_again(array_agg(id)) FROM people.person;
        SELECT count(*) FROM platform.club c, billing.mend_open(c.id);";
    sqlx::raw_sql(mixed).execute(&pool).await.unwrap();
    let days = "SELECT count(*), count(*) FILTER (WHERE x.kept IS DISTINCT FROM x.asked), count(DISTINCT x.asked) FROM (
        SELECT (SELECT coalesce(sum(f.minor), 0) FROM billing.falls_due f WHERE f.account_id = o.account_id AND f.due_on < d.before) AS kept, billing.overdue(o.account_id, d.before) AS asked
        FROM billing.owing o CROSS JOIN LATERAL (SELECT current_date + n AS before FROM unnest(ARRAY[-400, 0, 400]) n
          UNION SELECT f.due_on + n FROM billing.falls_due f, unnest(ARRAY[-1, 0, 1, 2]) n WHERE f.account_id = o.account_id AND f.due_on > '-infinity') d WHERE o.open_minor > 0 AND o.person_id IS NOT NULL) x";
    let (asked, off, sums): (i64, i64, i64) = sqlx::query_as(days).fetch_one(&pool).await.unwrap();
    assert!(asked > 300 && sums > 20, "{asked} questions with {sums} sums show little");
    assert_eq!(off, 0, "of {asked}");
    assert_eq!(days_off(&pool).await, 0);

    // Whatever makes it wrong, the daily work finds it, says so and puts it right. Another club is not looked at for it.
    let club: Uuid = sqlx::query_scalar("UPDATE billing.falls_due SET minor = minor + 7 WHERE (account_id, due_on) = (SELECT account_id, due_on FROM billing.falls_due ORDER BY 1, 2 LIMIT 1) RETURNING club_id")
        .fetch_one(&pool)
        .await
        .unwrap();
    let gone = "DELETE FROM billing.falls_due WHERE account_id = (SELECT max(account_id::text)::uuid FROM billing.falls_due WHERE club_id = $1)";
    assert!(sqlx::query(gone).bind(club).execute(&pool).await.unwrap().rows_affected() > 0);
    let nobody = "INSERT INTO billing.falls_due (account_id, club_id, due_on, minor) VALUES (gen_random_uuid(), $1, current_date - 9, 1)";
    sqlx::query(nobody).bind(club).execute(&pool).await.unwrap();
    assert_eq!(days_off(&pool).await, 3);
    let heard = Alarms::default();
    let listening = tracing::subscriber::set_default(tracing_subscriber::registry().with(heard.clone()));
    let app = common::program(&app).await;
    debts::daily(&app, club).await.unwrap();
    assert_eq!(days_off(&pool).await, 0);
    debts::daily(&app, club).await.unwrap();
    drop(listening);
    assert_eq!(*heard.0.lock().unwrap(), ["who_owes"]);
}

/// A table of which the rule of what is overdue depends has to renew the days, or be written only together with one that does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_table_that_says_what_is_overdue_renews_the_days(pool: PgPool) {
    let read = "WITH RECURSIVE r (name) AS (SELECT 'billing.due_days' COLLATE \"C\" UNION
        SELECT t[1] FROM r CROSS JOIN LATERAL (SELECT p.prosrc AS text FROM pg_proc p WHERE p.pronamespace::regnamespace::text || '.' || p.proname = r.name
          UNION ALL SELECT pg_get_viewdef(c.oid) FROM pg_class c WHERE c.relkind = 'v' AND c.relnamespace::regnamespace::text || '.' || c.relname = r.name) b, regexp_matches(b.text, '((?:billing|platform|memberships|people|desk)\\.[a-z_]+)', 'g') t)
      SELECT r.name FROM r JOIN pg_class c ON c.relkind = 'r' AND c.relnamespace::regnamespace::text || '.' || c.relname = r.name
      WHERE NOT EXISTS (SELECT 1 FROM pg_trigger t WHERE t.tgrelid = c.oid AND t.tgname LIKE 'touch%') ORDER BY 1";
    let without: Vec<String> = sqlx::query_scalar(read).fetch_all(&pool).await.unwrap();
    assert_eq!(without, ["billing.installment_plan", "billing.invoice", "billing.ledger_txn", "desk.sale"]);
}

/// Only the lists, the overview, and what keeps the rows may read them: `billing.owing`, and `billing.falls_due` with what is overdue. Whatever charges, stops or writes to somebody is not among them.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn only_lists_read_the_kept_rows(pool: PgPool) {
    let readers: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT p.proname::text FROM pg_proc p WHERE p.prosrc ~ 'billing\\.owing\\M' AND p.proname !~ '^(owing_|keep_owing$|unpaid_again$|falls_due_off$)'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(readers, Vec::<String>::new());
    // This one says why somebody has not paid, for the list of those who have not.
    let views: Vec<String> = sqlx::query_scalar("SELECT viewname::text FROM pg_views WHERE definition LIKE '%billing.owing%'").fetch_all(&pool).await.unwrap();
    assert_eq!(views, ["to_unpaid"]);
    let (mut folders, mut texts) = (vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")], Vec::new());
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                texts.push((path.file_name().unwrap().to_string_lossy().into_owned(), text));
            }
        }
    }
    let mut files: Vec<_> = texts.iter().filter(|(_, text)| text.contains("billing.owing") || text.contains("OWING")).map(|(name, _)| name.as_str()).collect();
    files.sort_unstable();
    // past.rs only moves the days of a demo, in these rows as in all others.
    assert_eq!(files, ["club_find.rs", "debts.rs", "demo_large.sql", "invoice_find.rs", "ledger.rs", "overview.rs", "past.rs", "people.rs", "people_find.rs"]);
    // The same for what is overdue by the day.
    let days = "SELECT DISTINCT p.proname::text FROM pg_proc p WHERE p.prosrc ~ 'billing\\.falls_due\\M' ORDER BY 1";
    let readers: Vec<String> = sqlx::query_scalar(days).fetch_all(&pool).await.unwrap();
    assert_eq!(readers, ["falls_due_off", "unpaid_again"]);
    let mut files: Vec<_> = texts.iter().filter(|(_, text)| text.contains("billing.falls_due")).map(|(name, _)| name.as_str()).collect();
    files.sort_unstable();
    assert_eq!(files, ["club_find.rs", "debts.rs", "demo_large.sql", "grants.sql", "past.rs"]);
    let debts = include_str!("../src/billing/debts.rs");
    let inside: Vec<&str> = debts
        .split("\nasync fn ")
        .flat_map(|f| f.split("\npub async fn "))
        .skip(1)
        .filter(|f| f.contains("billing.owing") || f.contains("billing.falls_due"))
        .map(|f| f.split('(').next().unwrap())
        .collect();
    assert_eq!(inside, ["refresh", "compare", "keep_days", "find"]);
}
