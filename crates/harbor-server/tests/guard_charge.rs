//! The last lock before money: no bill for a period, no charge and no money in the hand gets into the database unless
//! every rule lets it. Several steps of the database write these rules anew, and each has to keep those before it.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;

use common::payer::{Club, club};
use harbor::db::MIGRATIONS;
use sqlx::PgPool;

/// Every text a function was given, with the number of the step, the oldest first.
fn written(name: &str) -> Vec<(i64, String)> {
    let start = format!("FUNCTION platform.{name}(");
    let mut all = Vec::new();
    for step in MIGRATIONS.iter() {
        let mut rest = step.sql.as_str();
        while let Some(at) = rest.find(&start) {
            // A trigger only names it.
            if !(rest[..at].ends_with("CREATE ") || rest[..at].ends_with("CREATE OR REPLACE ")) {
                rest = &rest[at + start.len()..];
                continue;
            }
            let mut parts = rest[at..].splitn(3, "$$");
            let (_, body) = (parts.next().unwrap(), parts.next().unwrap());
            let lines: Vec<&str> = body.lines().map(|l| l.split("--").next().unwrap()).collect();
            all.push((step.version, lines.join("\n")));
            rest = parts.next().unwrap();
        }
    }
    all
}

/// What a rule goes by: the functions it asks, and the words and error codes in quotes. A sentence for people is neither.
fn goes_by(body: &str) -> BTreeSet<String> {
    let quoted = body.split('\'').skip(1).step_by(2).filter(|t| !t.is_empty() && !t.contains(' ')).map(|t| format!("'{t}'"));
    let asked = body.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).filter(|w| w.starts_with("platform.") || w.starts_with("billing."));
    quoted.chain(asked.map(Into::into)).collect()
}

#[test]
fn the_last_text_of_each_rule_keeps_what_every_step_before_it_asked() {
    for name in ["guard_charge", "may_charge", "may_charge_for", "why_not_charged"] {
        let mut all = written(name);
        let (last, body) = all.pop().unwrap();
        // What a rule leaves to another one counts as well.
        let (mut now, mut next) = (goes_by(&body), vec![body]);
        while let Some(body) = next.pop() {
            for asked in goes_by(&body).iter().filter_map(|w| w.strip_prefix("platform.")).filter(|w| *w != name) {
                if let Some((_, body)) = written(asked).pop() {
                    let more = goes_by(&body);
                    if !more.is_subset(&now) {
                        next.push(body);
                    }
                    now.extend(more);
                }
            }
        }
        for (step, before) in all {
            let gone: Vec<String> = goes_by(&before).difference(&now).cloned().collect();
            assert!(gone.is_empty(), "step {last} writes platform.{name} anew and forgets what step {step} asked: {gone:?}");
        }
    }
}

#[test]
fn what_a_rule_goes_by_is_read_from_its_text() {
    let read = goes_by("IF platform.credit_waits(a) THEN RAISE EXCEPTION 'credit did not come in' USING ERRCODE = 'HB027'; END IF; r ->> 'cause' = 'history'");
    let wanted = ["'HB027'", "'cause'", "'history'", "platform.credit_waits"];
    assert_eq!(read.iter().map(String::as_str).collect::<Vec<_>>(), wanted);
    assert!(written("guard_charge").len() >= 3, "the steps are found");
}

const BILL: &str = "INSERT INTO billing.invoice (id, club_id, account_id, kind, number, prefix, currency, net_minor, tax_minor, total_minor, issued_on, due_on,
    period_start, period_end, run_id, reason, bill_to, bill_from, actor)
  SELECT gen_random_uuid(), club_id, id, '{kind}', 1, 'T', 'USD', 1000, 0, 1000, '2026-01-01', '2026-01-01', {start}, {start}, {run}, 'test', '{}', '{}', '{}' FROM billing.account";
const PAYMENT: &str = "INSERT INTO billing.payment (id, club_id, account_id, how, amount_minor, taken_minor, currency, state, cause, actor)
  SELECT gen_random_uuid(), club_id, id, '{how}', 1000, CASE WHEN '{state}' = 'paid' THEN 1000 END, 'USD', '{state}', '{cause}', '{}' FROM billing.account";

fn bill(kind: &str, start: &str, run: &str) -> String {
    BILL.replace("{kind}", kind).replace("{start}", start).replace("{run}", run)
}

fn payment(how: &str, cause: &str, state: &str) -> String {
    PAYMENT.replace("{how}", how).replace("{cause}", cause).replace("{state}", state)
}

/// Whether the database takes the row while the club is like this: `ok`, or the code of the rule that refused it.
async fn tried(c: &Club, like: &str, row: &str) -> String {
    let mut tx = c.f.pool.begin().await.unwrap();
    // The club is put into its state without the rules of a switch, and those have tests of their own. The words a
    // payment may have as its cause come from another step.
    let like = format!(
        "ALTER TABLE billing.payment DROP CONSTRAINT payment_cause_check; SET LOCAL session_replication_role = replica; {like}; SET LOCAL session_replication_role = origin"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(like)).execute(&mut *tx).await.unwrap();
    let said = sqlx::raw_sql(sqlx::AssertSqlSafe(row.to_string())).execute(&mut *tx).await;
    tx.rollback().await.unwrap();
    match said {
        Ok(done) => {
            assert_eq!(done.rows_affected(), 1);
            "ok".into()
        }
        Err(e) => e.as_database_error().unwrap_or_else(|| panic!("{e}")).code().unwrap().into_owned(),
    }
}

/// The other system bills and charges.
const THERE: &str = "SELECT 1";
/// Harbor does, and nothing stands in its way.
const HERE: &str = "UPDATE platform.run_by SET runner = 'here', charge_from = now() - interval '1 day' WHERE area = 'payments'";
/// It switched, and nobody confirmed yet that the other system stopped.
const NOT_CONFIRMED: &str = "UPDATE platform.run_by SET runner = 'here', charge_from = NULL WHERE area = 'payments'";
/// A club without another system, whose first import stopped half way.
const HALF_IMPORTED: &str = "DELETE FROM platform.run_by WHERE area = 'payments'; UPDATE platform.import_batch SET half_written = true";
/// The last debit of the payer there has no certain end.
const LAST_CHARGE_OPEN: &str = "INSERT INTO platform.move_turn (id, move_id, what, name, started_by) SELECT gen_random_uuid(), id, 'club', 'test', '{}' FROM platform.move;
   INSERT INTO platform.last_charge (id, turn_id, account_id, settled, reason, said_by) SELECT gen_random_uuid(), t.id, a.id, false, 'test', '{}' FROM platform.move_turn t, billing.account a";
/// A credit of the payer did not come in with the import.
const CREDIT_WAITS: &str = "INSERT INTO platform.balance_out (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, amount_minor, file, line, cause, why)
   SELECT gen_random_uuid(), 'old', 'x', id, 'x', 'people', 'P1', 'C1', 'USD', '-10.00', -1000, 'balances', 1, 'x', 'x' FROM platform.import_batch LIMIT 1";

#[sqlx::test]
async fn every_rule_before_money_holds(pool: PgPool) {
    let c = club(pool, false).await;
    let day = "'2026-01-01'";
    let run = "gen_random_uuid()";
    let (period, of_a_run) = (bill("invoice", day, "NULL"), bill("invoice", "NULL", run));
    let (single, credit) = (bill("invoice", "NULL", "NULL"), bill("credit_note", day, run));
    let (card, debit) = (payment("card", "run", "sent"), payment("bank", "staff", "sent"));
    let (old_card, old_cash) = (payment("card", "history", "paid"), payment("cash", "history", "paid"));
    let (page_open, page_paid) = (payment("card", "link", "sent"), payment("bank", "link", "paid"));
    let (cash, desk_card, desk_debit) = (payment("cash", "staff", "paid"), payment("card", "desk", "sent"), payment("bank", "desk", "sent"));
    let charges = [&period, &of_a_run, &card, &debit, &page_open];
    let in_the_hand = [&cash, &desk_card, &desk_debit];
    let happened = [&single, &credit, &old_card, &old_cash, &page_paid];

    let last_charge_open = format!("{HERE}; {LAST_CHARGE_OPEN}");
    let mut wanted: Vec<(&str, &str, &str, &str)> = vec![
        ("the other system bills", THERE, "HB014", "HB020"),
        ("not confirmed", NOT_CONFIRMED, "HB014", "HB020"),
        ("the last charge there is open", &last_charge_open, "HB014", "HB020"),
        ("Harbor bills", HERE, "ok", "ok"),
    ];
    // From the step that keeps a list of balances an import could not bring.
    let credit_waits = format!("{HERE}; {CREDIT_WAITS}");
    if sqlx::query_scalar("SELECT to_regclass('platform.balance_out') IS NOT NULL").fetch_one(&c.f.pool).await.unwrap() {
        wanted.push(("a credit waits", &credit_waits, "HB027", "ok"));
    }
    for (what, like, charged, taken) in wanted {
        for row in charges {
            assert_eq!(tried(&c, like, row).await, charged, "{what}: {row}");
        }
        for row in in_the_hand {
            assert_eq!(tried(&c, like, row).await, taken, "{what}: {row}");
        }
        for row in happened {
            assert_eq!(tried(&c, like, row).await, "ok", "{what}: {row}");
        }
    }
    for (row, said) in [(&period, "HB015"), (&of_a_run, "HB015"), (&single, "ok"), (&card, "ok"), (&cash, "ok")] {
        assert_eq!(tried(&c, HALF_IMPORTED, row).await, said, "an import is open: {row}");
    }
}

#[sqlx::test]
async fn nothing_is_charged_while_a_club_changes_hands(pool: PgPool) {
    let c = club(pool, false).await;
    let mut switch = c.f.pool.begin().await.unwrap();
    sqlx::query("SELECT platform.changing_hands()").execute(&mut *switch).await.unwrap();
    for row in [bill("invoice", "'2026-01-01'", "NULL"), payment("card", "run", "sent"), payment("cash", "staff", "paid")] {
        let waits = format!("{HERE}; SET LOCAL lock_timeout = '200ms'");
        assert_eq!(tried(&c, &waits, &row).await, "55P03", "it has to wait for the switch: {row}");
    }
    switch.rollback().await.unwrap();
}
