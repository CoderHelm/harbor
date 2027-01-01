//! Tidewater's money: this month billed and charged, the next one waiting to be looked at,
//! some people who owe, a company that pays for its staff, and a payout that does not quite match.
//! Everything goes the way real billing goes. The copies of the public demo have half a year of it, see [`past`]. Anywhere
//! else only this month is billed, and the days of a few debts are moved back afterwards.

pub mod past;
mod story;

use chrono::{Days, Months, NaiveDate};
use harbor_core::zone::Zone;
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::accounts::account_for;
use super::invoices::{Line, New, hold, issue};
use super::owed::month_of;
use super::payments::{ByHand, by_hand};
use super::provider::{About, Notice, Outcome, Payout, PayoutLine};
use super::settings::{self, Club};
use super::{by_itself, debts, matching, payments, runs};
use crate::app::App;
use crate::db::fixed;
use crate::error::Result;

/// The order in which accounts `a` get their stories. Ids are new each time, so they would give the same person another card in every
/// demo. It begins at the end of the alphabet, which keeps the odd ones away from the top of every list.
const BY_NAME: &str = "(SELECT lower(p.last_name || ' ' || p.first_name) COLLATE \"C\" FROM people.person p WHERE p.id = a.person_id) DESC NULLS LAST,
    (SELECT min(r.source_key) FROM platform.import_record r WHERE r.file = 'people' AND r.target_id = a.person_id),
    (SELECT k.name FROM people.company k WHERE k.id = a.company_id)";

/// Fills in what is missing. Clubs that have billed anything are left alone.
pub async fn fill(app: &App) -> Result<()> {
    if past::Made::here(&mut *app.pool.acquire().await?).await?.is_some() {
        return Box::pin(story::tell(app)).await;
    }
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT c.id FROM platform.club c WHERE c.name LIKE 'Tidewater%' AND NOT EXISTS (SELECT 1 FROM billing.run WHERE club_id = c.id)
         ORDER BY (SELECT count(*) FROM billing.account WHERE club_id = c.id) DESC, c.name",
    )
    .fetch_all(&app.pool)
    .await?;
    for (n, id) in clubs.into_iter().enumerate() {
        let mut tx = app.pool.begin().await?;
        let club = settings::club(&mut tx, id).await?;
        decide(&mut tx, &club, n).await?;
        let (this, _) = month_of(club.today);
        if n == 0 {
            // As if this month had not been billed by the old system.
            sqlx::query("UPDATE memberships.membership SET billed_through = $2 WHERE club_id = $1 AND billed_through = $3")
                .bind(id)
                .bind(this - Days::new(1))
                .bind(this + Months::new(1) - Days::new(1))
                .execute(&mut *tx)
                .await?;
        }
        // The second club is still charged by the system it comes from.
        if n != 1 {
            sqlx::query("UPDATE platform.run_by r SET runner = 'here', charge_from = platform.moment($2::date::timestamp, c.zone_moments, c.zone_offsets), version = r.version + 1 FROM platform.club c WHERE c.id = $1 AND r.club_id = c.id AND r.area = 'payments'")
                .bind(id)
                .bind(this)
                .execute(&mut *tx)
                .await?;
        }
        if n == 0 {
            behave(&mut tx, id).await?;
            company(&mut tx, &club, this).await?;
        }
        tx.commit().await?;
        if n == 0 {
            let run = a_run(app, id, this).await?;
            // A few first, and then the others.
            sqlx::query(fixed(format!(
                "UPDATE billing.run_item SET first = true WHERE id IN (SELECT i.id FROM billing.run_item i JOIN billing.account a ON a.id = i.account_id
                   WHERE i.run_id = $1 AND i.state = 'new' ORDER BY {BY_NAME}, i.total_minor LIMIT 5)"
            )))
            .bind(run)
            .execute(&app.pool)
            .await?;
            for first in [true, false] {
                sqlx::query("UPDATE billing.run SET state = 'running', first_only = $3, approved_by = $4, started_by = $2, started_at = coalesce(started_at, now()), version = version + 1 WHERE id = $1")
                    .bind(run)
                    .bind(staff())
                    .bind(first)
                    .bind(omar())
                    .execute(&app.pool)
                    .await?;
                Box::pin(runs::bill(app, run, None)).await?;
            }
            app.publish().await;
            Box::pin(after(app, &club)).await?;
        } else {
            debts::daily(app, id).await?;
        }
        let next = a_run(app, id, this + Months::new(1)).await?;
        // The second club is not billed here.
        if n != 1 {
            starts_by_itself(app, id, next).await?;
        }
    }
    // Each copy of the demo has this database, and files of its own.
    sqlx::query("UPDATE billing.on_record SET kept = false, asked_kept = false").execute(&app.pool).await?;
    app.publish().await;
    Ok(())
}

fn staff() -> Value {
    json!({ "kind": "staff", "name": "Petra Holm" })
}

fn omar() -> Value {
    json!({ "kind": "staff", "name": "Omar Haddad" })
}

async fn decide(tx: &mut PgConnection, club: &Club, n: usize) -> Result<()> {
    let provider = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.provider_account (id, club_id, provider, key_name, settings, state) VALUES ($1, $2, 'demo', 'demo', '{}', 'on') ON CONFLICT DO NOTHING")
        .bind(provider)
        .bind(club.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE billing.club_settings SET legal_name = $2, address = $3, tax_number = '00-0000000', invoice_note = 'Questions about this invoice? Ask at the front desk or write to billing@example.com.',
           default_tax = 'sales', terms_days = 14 WHERE club_id = $1",
    )
    .bind(club.id)
    .bind(format!("{} LLC", club.name))
    .bind(["12 Quay Road\nTidewater 10014", "4 Pilot Lane\nTidewater 10022", "88 Tern Avenue\nTidewater 10031", "1 Windlass Court\nTidewater 10040"][n % 4])
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO billing.tax_category (club_id, code, name) VALUES ($1, 'sales', 'Sales tax') ON CONFLICT DO NOTHING")
        .bind(club.id)
        .execute(&mut *tx)
        .await?;
    for (name, rate) in [("State", 40_000), ("City", 45_000)] {
        sqlx::query("INSERT INTO billing.tax_rate (id, club_id, category, name, rate_ppm, starts_on) VALUES ($1, $2, 'sales', $3, $4, '2020-01-01')")
            .bind(Uuid::now_v7())
            .bind(club.id)
            .bind(name)
            .bind(rate)
            .execute(&mut *tx)
            .await?;
    }
    // Swimming lessons for juniors are not taxed, and are booked on their own.
    sqlx::query("INSERT INTO billing.ledger_account VALUES ('lessons', 'Lessons', 'income') ON CONFLICT DO NOTHING").execute(&mut *tx).await?;
    sqlx::query("INSERT INTO billing.club_ledger (club_id, code, name, export_code) VALUES ($1, 'income', 'Membership income', '4000'), ($1, 'lessons', 'Lessons', '4100'), ($1, 'tax', 'Sales tax to pay on', '2200') ON CONFLICT DO NOTHING")
        .bind(club.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO billing.accounting_map (club_id, plan_id, ledger_code, tax_category) SELECT $1, id, 'lessons', 'none' FROM catalog.plan WHERE name = 'Junior Swim Team' ON CONFLICT DO NOTHING")
        .bind(club.id)
        .execute(tx)
        .await?;
    Ok(())
}

/// Some cards are out of money, a few have expired, one was stolen, and one answer gets lost. Two bank debits stay on
/// their way, and two people have no way to pay.
async fn behave(tx: &mut PgConnection, club: Uuid) -> Result<()> {
    sqlx::query(fixed(format!(
        "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, is_default)
         SELECT gen_random_uuid(), id, 'demo', 'tok_demo_later_' || id, 'card', 'Visa ending ' || lpad((n * 37 % 10000)::text, 4, '0'), true
         FROM (SELECT a.id, row_number() OVER (ORDER BY {BY_NAME}) AS n FROM billing.account a WHERE a.club_id = $1 AND a.person_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = a.id)
           AND EXISTS (SELECT 1 FROM memberships.membership s WHERE s.account_id = a.id AND s.state = 'active' AND s.ends_on IS NULL)) x WHERE n > 2"
    )))
    .bind(club)
    .execute(&mut *tx)
    .await?;
    sqlx::query(fixed(format!(
        "UPDATE billing.payment_method m SET token_ref = m.token_ref || x.word, expires_on = CASE WHEN x.word = '_expired' THEN date_trunc('month', platform.today($1))::date - 1 ELSE m.expires_on END FROM (
           SELECT m.id, CASE WHEN kind = 'bank' THEN CASE WHEN n <= 2 THEN '_pending' END WHEN n = 20 THEN '_silent' WHEN n % 97 = 11 THEN '_stolen'
             WHEN n = 31 OR n % 53 = 13 THEN '_expired' WHEN n % 16 = 7 THEN '_declined' END AS word
           FROM (SELECT m.id, m.kind, row_number() OVER (PARTITION BY m.kind ORDER BY {BY_NAME}, m.token_ref) AS n FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id
             WHERE a.club_id = $1 AND EXISTS (SELECT 1 FROM memberships.membership s WHERE s.account_id = a.id AND s.state = 'active' AND s.ends_on IS NULL)) m) x
         WHERE x.id = m.id AND x.word IS NOT NULL"
    )))
    .bind(club)
    .execute(tx)
    .await?;
    Ok(())
}

/// A company that pays a fixed amount toward what a few of its people pay, and what the bills of all companies say.
async fn company(tx: &mut PgConnection, club: &Club, from: NaiveDate) -> Result<()> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO people.company (id, name, contact_name, contact_email) VALUES ($1, 'Lantern and Sons', 'Oona Fell', 'office@lantern.example.com')",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE people.company c SET bill_email = coalesce(contact_email, 'accounts@example.com'), address = x.n || ' Lantern Street' || chr(10) || 'Tidewater 10014', tax_number = '00-11111' || lpad(x.n::text, 2, '0')
         FROM (SELECT id, row_number() OVER (ORDER BY name) AS n FROM people.company) x WHERE x.id = c.id",
    )
    .execute(&mut *tx)
    .await?;
    let account = account_for(tx, (club.id, &club.currency), None, Some(id)).await?;
    sqlx::query("UPDATE billing.account SET terms_days = 30, po_number = 'PO 2210' WHERE id = $1").bind(account).execute(&mut *tx).await?;
    let staff: Vec<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id JOIN catalog.plan p ON p.id = m.plan_id WHERE m.club_id = $1 AND m.state = 'active' AND m.ends_on IS NULL AND p.name = 'One Club'
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_share WHERE membership_id = m.id) ORDER BY {BY_NAME}, m.starts_on,
             (SELECT min(r.source_key) FROM platform.import_record r WHERE r.file = 'memberships' AND r.target_id = m.id) LIMIT 6"
    )))
    .bind(club.id)
    .fetch_all(&mut *tx)
    .await?;
    for membership in staff {
        sqlx::query("INSERT INTO billing.split (id, membership_id, account_id, amount_minor, starts_on, note) VALUES ($1, $2, $3, 4000, $4, 'Staff benefit')")
            .bind(Uuid::now_v7())
            .bind(membership)
            .bind(account)
            .bind(from)
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

async fn a_run(app: &App, club: Uuid, month: NaiveDate) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.run (id, club_id, kind, period_start, period_end, created_by) VALUES ($1, $2, 'bill', $3, $4, $5)")
        .bind(id)
        .bind(club)
        .bind(month)
        .bind(month_of(month).1)
        .bind(staff())
        .execute(&app.pool)
        .await?;
    runs::preview(app, id).await?;
    Ok(id)
}

/// Omar decided it some time ago, and the next month has been worked out already.
async fn starts_by_itself(app: &App, club: Uuid, run: Uuid) -> Result<()> {
    let month: NaiveDate = sqlx::query_scalar("SELECT period_start FROM billing.run WHERE id = $1").bind(run).fetch_one(&app.pool).await?;
    if switched_on(app, club, month).await? {
        sqlx::query("UPDATE billing.by_itself SET decided_at = now() - interval '40 days' WHERE club_id = $1").bind(club).execute(&app.pool).await?;
    }
    sqlx::query("UPDATE billing.by_itself SET month = $2, looked_at = now() WHERE club_id = $1").bind(club).bind(month).execute(&app.pool).await?;
    // The first run after a move is a person's.
    let first: bool = sqlx::query_scalar("SELECT billing.first_run_due($1)").bind(club).fetch_one(&app.pool).await?;
    if first { Ok(()) } else { bills_itself(app, run).await }
}

/// From this month on Harbor bills the club by itself. Says whether that was decided just now.
async fn switched_on(app: &App, club: Uuid, month: NaiveDate) -> Result<bool> {
    let new = sqlx::query("INSERT INTO billing.by_itself (club_id, bills, decided_by, month) VALUES ($1, true, $2, $3) ON CONFLICT DO NOTHING")
        .bind(club)
        .bind(omar())
        .bind(month)
        .execute(&app.pool)
        .await?
        .rows_affected()
        == 1;
    if new {
        sqlx::query("INSERT INTO billing.by_itself_time (club_id, from_month) VALUES ($1, $2)").bind(club).bind(month).execute(&app.pool).await?;
    }
    Ok(new)
}

/// A run that nobody has to start.
async fn bills_itself(app: &App, run: Uuid) -> Result<()> {
    let (month, zone): (NaiveDate, String) =
        sqlx::query_as("SELECT r.period_start, c.time_zone FROM billing.run r JOIN platform.club c ON c.id = r.club_id WHERE r.id = $1")
            .bind(run)
            .fetch_one(&app.pool)
            .await?;
    sqlx::query("UPDATE billing.run SET by_itself = true, due_at = $2, created_by = $3 WHERE id = $1")
        .bind(run)
        .bind(by_itself::due_at(month, 1, 6, Zone::of_club(&zone)))
        .bind(super::harbor())
        .execute(&app.pool)
        .await?;
    Ok(())
}

fn line(description: &str, amount_minor: i64, ledger_code: &str) -> Line {
    Line {
        description: description.into(),
        detail: None,
        amount_minor,
        tax_category: if ledger_code == "lessons" { "none" } else { "sales" }.into(),
        ledger_code: ledger_code.into(),
        membership_id: None,
        plan_id: None,
        person_id: None,
        period: None,
        days: None,
        once_key: None,
        fixed: None,
    }
}

/// What the desk and the office did since the run.
async fn after(app: &App, club: &Club) -> Result<()> {
    returned(app, club).await?;
    let actor = staff();
    let mut tx = app.pool.begin().await?;
    // People paying at the desk.
    let some: Vec<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT a.id FROM billing.account a WHERE a.club_id = $1 AND a.person_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id) ORDER BY {BY_NAME} LIMIT 8"
    )))
    .bind(club.id)
    .fetch_all(&mut *tx)
    .await?;
    let desk = [
        ("Private swimming lesson", 8_500, "lessons", "cash"),
        ("Locker for a year", 12_000, "other_income", "check"),
        ("Guest pass", 3_000, "other_income", "cash"),
        ("Court hire", 6_000, "other_income", "check"),
    ];
    for (n, account) in some.iter().enumerate() {
        let payer = hold(&mut tx, *account).await?;
        let (what, amount, code, how) = desk[n % desk.len()];
        let made = issue(
            &mut tx,
            club,
            &payer,
            New { lines: vec![line(what, amount, code)], due_on: None, period: None, run_id: None, taxed_on: club.today, actor: &actor },
        )
        .await?;
        if n < 7 && made.open > 0 {
            let reference = format!("{}", 1041 + n);
            let paid = ByHand {
                how,
                amount: made.open,
                invoice: Some(made.id),
                reference: (how == "check").then_some(reference.as_str()),
                received_on: None,
                cause: "staff",
            };
            by_hand(&mut tx, club, &payer, &paid, &actor).await?;
        }
    }
    // A wire nobody has been found for.
    let deposit = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.deposit (id, club_id, kind, amount_minor, currency, received_on, reference, state, actor) VALUES ($1, $2, 'wire', 77400, $3, $4, 'Lantern Dec', 'waiting', $5)")
        .bind(deposit)
        .bind(club.id)
        .bind(&club.currency)
        .bind(club.today)
        .bind(&actor)
        .execute(&mut *tx)
        .await?;
    let p = super::ledger::Post {
        club: club.id,
        kind: "deposit",
        source: deposit,
        on: club.today,
        currency: &club.currency,
        memo: "Deposit at the bank",
        actor: &actor,
    };
    super::ledger::post(&mut tx, p, &[("bank", None, 77_400), ("unmatched", None, -77_400)]).await?;
    payout(&mut tx, club).await?;
    // Debts that are not all from today. The bank debit that came back is.
    sqlx::query(fixed(format!(
        "UPDATE billing.debt_case d SET opened_on = opened_on - (ARRAY[0, 3, 4, 7, 9, 15, 22, 1])[1 + n % 8]
         FROM (SELECT c.id, row_number() OVER (ORDER BY {BY_NAME})::int AS n FROM billing.debt_case c JOIN billing.account a ON a.id = c.account_id WHERE c.club_id = $1
           AND NOT EXISTS (SELECT 1 FROM billing.payment p WHERE p.account_id = c.account_id AND p.how = 'bank' AND p.state = 'declined')) x WHERE x.id = d.id"
    )))
    .bind(club.id)
    .execute(&mut *tx)
    .await?;
    // A card is tried once a day, and today it was. Without this, a try whose day is over would wait in the past.
    sqlx::query(
        "INSERT INTO billing.debt_step_done (case_id, step_id, done_on) SELECT d.id, s.id, d.opened_on + s.after_days FROM billing.debt_case d JOIN billing.debt_step s ON s.club_id = d.club_id
         WHERE d.club_id = $1 AND d.state = 'open' AND s.ended_at IS NULL AND s.action = 'retry' AND d.opened_on + s.after_days <= $2 ON CONFLICT DO NOTHING",
    )
    .bind(club.id)
    .bind(club.today)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    debts::daily(app, club.id).await?;

    let mut tx = app.pool.begin().await?;
    let owing: Vec<(Uuid, i64)> =
        sqlx::query_as(fixed(format!(
            "SELECT c.id, billing.overdue(c.account_id, $2) FROM billing.debt_case c JOIN billing.account a ON a.id = c.account_id WHERE c.club_id = $1 AND c.state = 'open' ORDER BY c.opened_on, {BY_NAME}"
        )))
            .bind(club.id)
            .bind(club.today + Days::new(1))
            .fetch_all(&mut *tx)
            .await?;
    for (n, (case, due)) in owing.iter().enumerate() {
        if n == 1 {
            sqlx::query("INSERT INTO billing.write_off (id, case_id, amount_minor, currency, reason, asked_by) VALUES ($1, $2, $3, $4, 'Moved abroad and cannot be reached', $5)")
                .bind(Uuid::now_v7())
                .bind(case)
                .bind(due)
                .bind(&club.currency)
                .bind(omar())
                .execute(&mut *tx)
                .await?;
        }
        if n % 5 == 3 {
            sqlx::query("UPDATE billing.debt_case SET promised_on = $2, promised_minor = $3, promise_note = 'Will pay after payday' WHERE id = $1")
                .bind(case)
                .bind(club.today + Days::new(3))
                .bind(due)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// The bank sends one debit back.
async fn returned(app: &App, club: &Club) -> Result<()> {
    let sent: Option<(Uuid, Uuid, String)> = sqlx::query_as(fixed(format!(
        "SELECT m.id, m.provider_account_id, m.provider_ref FROM billing.payment m JOIN billing.account a ON a.id = m.account_id WHERE m.club_id = $1 AND m.how = 'bank' AND m.state = 'pending' ORDER BY {BY_NAME} LIMIT 1"
    )))
    .bind(club.id)
    .fetch_optional(&app.pool)
    .await?;
    let Some((payment, account, provider_ref)) = sent else { return Ok(()) };
    let text = "The bank sent it back. There was not enough money in the account.";
    let outcome = Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: "R01".into(), text: text.into() };
    let about = About::Charge { reference: Some(payment), provider_ref, outcome };
    payments::pretend_notice(app, account, &Notice { id: format!("returned:{payment}"), kind: "charge".into(), about, seen: Default::default() }).await
}

/// The first payout, with one payment short and one nobody knows.
async fn payout(tx: &mut PgConnection, club: &Club) -> Result<()> {
    let provider: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 AND provider = 'demo'").bind(club.id).fetch_one(&mut *tx).await?;
    let paid: Vec<(String, i64)> =
        sqlx::query_as(fixed(format!(
            "SELECT m.provider_ref, m.taken_minor FROM billing.payment m JOIN billing.account a ON a.id = m.account_id WHERE m.provider_account_id = $1 AND m.state = 'paid' ORDER BY {BY_NAME}, m.taken_minor LIMIT 60"
        )))
            .bind(provider)
            .fetch_all(&mut *tx)
            .await?;
    let mut lines: Vec<PayoutLine> = paid
        .into_iter()
        .enumerate()
        .map(|(n, (provider_ref, amount))| PayoutLine {
            what: None,
            line_ref: provider_ref.clone(),
            kind: "payment".into(),
            provider_ref: Some(provider_ref),
            payment_ref: None,
            gross_minor: if n == 12 { amount - 500 } else { amount },
            fee_minor: harbor_core::tax::part(amount, 26, 1000) + 10,
        })
        .collect();
    lines.push(PayoutLine {
        what: None,
        line_ref: "terminal_0041".into(),
        kind: "payment".into(),
        provider_ref: Some("terminal_0041".into()),
        payment_ref: None,
        gross_minor: 4_200,
        fee_minor: 119,
    });
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
    let sent = Payout { provider_ref: format!("demo_po_{}", club.today), arrived_on: club.today, net_minor, currency: club.currency.clone(), lines };
    matching::arrived(tx, provider, &[sent], None).await
}
