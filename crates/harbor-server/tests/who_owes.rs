//! The list of who owes reads rows that are kept ready. They have to say what the ledger and the rules say, always.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;
use std::fmt::Debug;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Client, app, with_person};
use harbor::billing::debts;
use harbor::{app::App, demo};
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

async fn off(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM platform.club c, billing.owing_off(c.id)").fetch_one(pool).await.unwrap()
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
    let needs = same(&pool, &client, &ORDERS).await;
    debts::refresh(&app).await.unwrap();
    assert_eq!(off(&pool).await, 0);
    assert_eq!(same(&pool, &client, &ORDERS[..1]).await, needs);

    // A new name counts at once.
    let renamed = "UPDATE people.person SET last_name = 'Zzyx' WHERE id = (SELECT person_id FROM billing.owing WHERE open_minor > 0 AND person_id IS NOT NULL ORDER BY account_id LIMIT 1)";
    sqlx::query(renamed).execute(&pool).await.unwrap();
    assert_eq!(off(&pool).await, 0);
    assert_eq!(client.get("/v1/billing/debts?search=zzyx").await.body["people"], 1);

    // New rules of a club hold at once, before anything is worked out again.
    sqlx::query("UPDATE billing.provider_account SET state = 'off'").execute(&pool).await.unwrap();
    let all = same(&pool, &client, &ORDERS[..1]).await;
    debts::refresh(&app).await.unwrap();
    let behind = "SELECT count(*) FROM billing.owing a JOIN billing.owing_rules r ON r.club_id = a.club_id JOIN billing.debt_case d ON d.account_id = a.account_id AND d.state = 'open' WHERE a.rules <> r.number";
    assert_eq!(sqlx::query_scalar::<_, i64>(behind).fetch_one(&pool).await.unwrap(), 0);
    assert_eq!(same(&pool, &client, &ORDERS[..1]).await, all);

    // Whatever makes a row wrong, the daily work finds it.
    let club: Uuid = sqlx::query_scalar("UPDATE billing.owing SET open_minor = open_minor + 1 WHERE account_id = (SELECT min(account_id::text)::uuid FROM billing.owing WHERE open_minor > 0) RETURNING club_id")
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

/// Everything that has a time is put one day back and nothing else happens, as when a day passes without a change.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn days_that_pass_without_a_change_change_the_list_as_the_rules_do(pool: PgPool) {
    let (_, client) = filled(&pool).await;
    // Cards that rest for 30 days, from different days on, and one that can be used until today.
    let rest = "WITH picked AS (SELECT f.id, row_number() OVER (ORDER BY f.id) AS nr FROM billing.payment_failure f JOIN billing.debt_case d ON d.account_id = f.account_id AND d.state = 'open'
        JOIN billing.payment_method m ON m.id = f.method_id AND m.is_default AND m.ended_at IS NULL LIMIT 8)
      UPDATE billing.payment_failure f SET next = 'rest', lifted_at = NULL, lifted_by = NULL, created_at = now() - s.nr * interval '3 days' FROM picked s WHERE s.id = f.id";
    assert!(sqlx::query(rest).execute(&pool).await.unwrap().rows_affected() > 2);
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
    let mut seen = BTreeSet::from([same(&pool, &client, &ORDERS[..1]).await]);
    for _ in 0..32 {
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
        for (table, back) in &columns {
            sqlx::query(AssertSqlSafe(format!("UPDATE billing.{table} SET {back}"))).execute(&mut *tx).await.unwrap();
        }
        tx.commit().await.unwrap();
        seen.insert(same(&pool, &client, &ORDERS[..1]).await);
        assert_eq!(off(&pool).await, 0);
    }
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
    // The number of the rules itself, and what is read only about a payment another system took. Such a payer is asked about each time.
    let known = [
        "billing.billed_days",
        "billing.owing_rules",
        "billing.refund",
        "memberships.membership",
        "platform.import_batch",
        "platform.import_record",
        "platform.person_here",
        "platform.run_by",
    ];
    assert_eq!(without, known);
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
