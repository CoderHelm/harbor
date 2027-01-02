//! What happened at Tidewater in the last half year, one day after the other, with today as the last one.
//! Three clubs bill on the first of each month. The second still belongs to the system it comes from.

use chrono::{Datelike, Days, Months, NaiveDate, Utc};
use futures_util::future::try_join_all;
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::past::{self, Day, Past};
use super::{BY_NAME, a_run, bills_itself, company, decide, line, omar, staff, starts_by_itself, switched_on};
use crate::app::App;
use crate::billing::invoices::{Line, New, hold, issue};
use crate::billing::owed::month_of;
use crate::billing::payments::{self, Began, ByHand, Want, begin_charge, by_hand, give_back};
use crate::billing::provider::{About, Notice, Outcome, Payout, PayoutLine};
use crate::billing::settings::{self, Club};
use crate::billing::{debts, harbor, ledger, matching, runs};
use crate::db::fixed;
use crate::error::Result;

/// The numbers of the first checks. Each one after them is one higher.
const CHECKS: usize = 1041;

struct Tale<'a> {
    app: &'a App,
    /// The largest first. That one has the longest story.
    clubs: Vec<Uuid>,
}

/// A club that Harbor bills.
struct Billed<'a> {
    app: &'a App,
    id: Uuid,
    largest: bool,
    /// Checks taken so far.
    checks: usize,
    /// How many people have bought something at the desk so far.
    sold: usize,
    /// Whether the payout that does not match has come.
    fell_short: bool,
}

pub async fn tell(app: &App) -> Result<()> {
    let clubs: Vec<Uuid> = sqlx::query_scalar(
        "SELECT c.id FROM platform.club c WHERE c.name LIKE 'Tidewater%' ORDER BY (SELECT count(*) FROM billing.account WHERE club_id = c.id) DESC, c.name",
    )
    .fetch_all(&app.pool)
    .await?;
    // All of them count by the clock of the club where the day begins last. Each has its own back at the end.
    let zones: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, time_zone FROM platform.club ORDER BY platform.local(now(), zone_moments, zone_offsets), id").fetch_all(&app.pool).await?;
    let Some((_, zone)) = zones.first() else { return Ok(()) };
    sqlx::query("UPDATE platform.club SET time_zone = $1 WHERE time_zone <> $1").bind(zone).execute(&app.pool).await?;
    let tale = Tale { app, clubs };
    let mut billed: Vec<Billed> =
        tale.billed().into_iter().map(|(n, id)| Billed { app, id, largest: n == 0, checks: 0, sold: 0, fell_short: n != 0 }).collect();
    let today: NaiveDate =
        sqlx::query_scalar("SELECT platform.local(now(), moments, offsets)::date FROM platform.zone WHERE name = $1").bind(zone).fetch_one(&app.pool).await?;
    let Some(last) = past::last_minute(today, zones.iter().map(|z| z.1.as_str())) else { return Ok(()) };
    let mut past = Past::begin(&mut *app.pool.acquire().await?, zone, last).await?;
    let days = past::days(today);
    let Some(first) = days.first() else { return Ok(()) };
    tale.before(first.on).await?;
    for day in &days {
        let began = std::time::Instant::now();
        past.turn_to(&app.pool, *day).await?;
        let moved = began.elapsed().as_millis();
        // The clubs have nothing to do with each other, so their days go by side by side.
        try_join_all(billed.iter_mut().map(|club| Box::pin(club.day(*day)))).await?;
        if day.ago() == 0 {
            tale.today(*day).await?;
        }
        tracing::debug!(day = %day.on, moved, all = began.elapsed().as_millis(), "a day of the demo went by");
        app.publish().await;
    }
    past.today_is_done(&app.pool).await?;
    if let Some(second) = tale.clubs.get(1) {
        past.came_today(&app.pool, *second).await?;
    }
    for (club, zone) in &zones {
        sqlx::query("UPDATE platform.club SET time_zone = $2 WHERE id = $1 AND time_zone <> $2").bind(club).bind(zone).execute(&app.pool).await?;
    }
    // The hour of the next run is one of the club's own clock.
    for club in &billed {
        let next: Uuid = sqlx::query_scalar("SELECT id FROM billing.run WHERE club_id = $1 AND state = 'ready'").bind(club.id).fetch_one(&app.pool).await?;
        starts_by_itself(app, club.id, next).await?;
    }
    // Each copy of the demo has this database, and files of its own.
    sqlx::query("UPDATE billing.on_record SET kept = false, asked_kept = false").execute(&app.pool).await?;
    kept_lists(app).await?;
    past::sound(&app.pool).await
}

/// Works out anew what is kept beside the books.
async fn kept_lists(app: &App) -> Result<()> {
    for sql in [
        "SELECT billing.keep_owing(ARRAY(SELECT id FROM billing.account), true)::text",
        "SELECT billing.unpaid_again(ARRAY(SELECT DISTINCT person_id FROM billing.account WHERE person_id IS NOT NULL))::text",
        "SELECT count(billing.mend_banked(id))::text FROM platform.club",
        "SELECT count(billing.keep_payout_usual(provider_account_id))::text FROM billing.payout_usual",
    ] {
        sqlx::query(sql).execute(&app.pool).await?;
    }
    Ok(())
}

impl Tale<'_> {
    /// The clubs that Harbor bills, with their place in the list.
    fn billed(&self) -> Vec<(usize, Uuid)> {
        self.clubs.iter().copied().enumerate().filter(|c| c.0 != 1).collect()
    }

    /// The clubs decide how they bill, and Harbor bills three of them from this day on.
    async fn before(&self, from: NaiveDate) -> Result<()> {
        let mut tx = self.app.pool.begin().await?;
        for (n, id) in self.clubs.iter().enumerate() {
            let club = settings::club(&mut tx, *id).await?;
            decide(&mut tx, &club, n).await?;
        }
        for (n, id) in self.billed() {
            // As if the old system had stopped the day before, and most people had paid it for the first months already.
            // Making the demo would take twice as long if everybody was billed in all of them. What is paid for a year is paid.
            sqlx::query(fixed(format!(
                "UPDATE memberships.membership m SET billed_through = greatest(CASE WHEN x.n % 4 = 0 THEN $2::date ELSE $3::date END, m.starts_on) - 1
                 FROM catalog.plan p, (SELECT a.id, row_number() OVER (ORDER BY {BY_NAME}) AS n FROM billing.account a WHERE a.club_id = $1) x
                 WHERE p.id = m.plan_id AND x.id = m.account_id AND m.club_id = $1 AND p.billing_cadence = 'monthly' AND m.billed_through >= $2"
            )))
            .bind(id)
            .bind(from)
            .bind(from + Months::new(ONLY_SOME))
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE platform.run_by r SET runner = 'here', since = platform.moment($2::date::timestamp, c.zone_moments, c.zone_offsets), charge_from = platform.moment($2::date::timestamp, c.zone_moments, c.zone_offsets), version = r.version + 1 FROM platform.club c WHERE c.id = $1 AND r.club_id = c.id AND r.area = 'payments'")
                .bind(id)
                .bind(from)
                .execute(&mut *tx)
                .await?;
            everybody_can_pay(&mut tx, id).await?;
            if n == 0 {
                let club = settings::club(&mut tx, id).await?;
                company(&mut tx, &club, from).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// What is the same at every club on the last day.
    async fn today(&self, day: Day) -> Result<()> {
        if let Some(second) = self.clubs.get(1) {
            debts::daily(self.app, *second).await?;
        }
        if let Some(largest) = self.clubs.first() {
            who_owes(self.app, *largest).await?;
        }
        for id in &self.clubs {
            a_run(self.app, *id, month_of(day.on).0 + Months::new(1)).await?;
        }
        Ok(())
    }
}

impl Billed<'_> {
    async fn day(&mut self, day: Day) -> Result<()> {
        let (app, id) = (self.app, self.id);
        if day.on.day0() == 0 {
            cards(app, id, day).await?;
            self.bill(day).await?;
        }
        if day.since_billing() == 3 {
            from_the_bank(app, id).await?;
        }
        if [3, 7].contains(&day.since_billing()) {
            paid_after_all(app, id, day).await?;
        }
        if [3, 14].contains(&day.since_billing()) {
            companies_pay(app, id).await?;
        }
        let falls_short = !self.fell_short && falls_short(day);
        self.fell_short |= payout(app, id, falls_short).await? && falls_short;
        if self.largest {
            self.office(day).await?;
        } else if day.on.day().is_multiple_of(2) {
            self.desk(1).await?;
        }
        debts::daily(app, id).await
    }

    async fn bill(&self, day: Day) -> Result<()> {
        let (app, club) = (self.app, self.id);
        let run = a_run(app, club, day.on).await?;
        if !day.is_first() {
            // From the second month on nobody starts it.
            bills_itself(app, run).await?;
            let mut started = harbor();
            started["decided_by"] = omar();
            sqlx::query("UPDATE billing.run SET state = 'running', started_by = $2, started_at = now(), version = version + 1 WHERE id = $1")
                .bind(run)
                .bind(started)
                .execute(&app.pool)
                .await?;
            runs::bill(app, run, None).await?;
            return Ok(());
        }
        sqlx::query(fixed(format!(
            "UPDATE billing.run_item SET first = true WHERE id IN (SELECT i.id FROM billing.run_item i JOIN billing.account a ON a.id = i.account_id
                   WHERE i.run_id = $1 AND i.state = 'new' ORDER BY {BY_NAME}, i.total_minor LIMIT 5)"
        )))
        .bind(run)
        .execute(&app.pool)
        .await?;
        // The very first run bills a few people, and then the others.
        for first in [true, false] {
            sqlx::query("UPDATE billing.run SET state = 'running', first_only = $3, approved_by = $4, started_by = $2, started_at = coalesce(started_at, now()), version = version + 1 WHERE id = $1")
                .bind(run)
                .bind(staff())
                .bind(first)
                .bind(omar())
                .execute(&app.pool)
                .await?;
            runs::bill(app, run, None).await?;
        }
        switched_on(app, club, day.on + Months::new(1)).await?;
        Ok(())
    }

    /// What the office of the largest club did on a day.
    async fn office(&mut self, day: Day) -> Result<()> {
        let (app, id) = (self.app, self.id);
        if day.ago() == 34 {
            self.returned_check().await?;
        }
        if day.ago() == 27 {
            the_check_came_back(app, id).await?;
        }
        for (ago, lines) in LATE {
            if day.ago() == *ago {
                on_an_invoice(app, id, lines).await?;
            }
        }
        match (day.ago(), day.months_ago(), day.since_billing()) {
            (16, ..) => a_refund(app, id).await?,
            (19, ..) => disputed(app, id, "open", Some(26)).await?,
            (_, 3, 14) => disputed(app, id, "open", Some(14)).await?,
            (_, 3, 21) => disputed(app, id, "won", None).await?,
            _ => {}
        }
        if day.ago() > 0 {
            return self.desk(2).await;
        }
        self.desk(7).await?;
        still_open(app, id).await?;
        a_wire(app, id).await
    }

    /// People paying at the desk.
    async fn desk(&mut self, how_many: i64) -> Result<()> {
        let sales = [
            ("Private swimming lesson", 8_500, "lessons", "cash"),
            ("Locker for a year", 12_000, "other_income", "check"),
            ("Guest pass", 3_000, "other_income", "cash"),
            ("Court hire", 6_000, "other_income", "check"),
            ("Swimming cap and goggles", 3_800, "other_income", "cash"),
            ("Racket repair", 2_500, "other_income", "cash"),
            ("Swimming course, five evenings", 14_000, "lessons", "check"),
        ];
        let mut tx = self.app.pool.begin().await?;
        let club = settings::club(&mut tx, self.id).await?;
        for account in at_the_desk(&mut tx, self.id, self.sold, how_many).await? {
            let (what, amount, code, how) = sales[self.sold % sales.len()];
            self.sold += 1;
            let number = (how == "check").then(|| (CHECKS + self.checks).to_string());
            self.checks += usize::from(number.is_some());
            sale(&mut tx, &club, account, line(what, amount, code), how, number.as_deref()).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    async fn returned_check(&mut self) -> Result<()> {
        let mut tx = self.app.pool.begin().await?;
        let club = settings::club(&mut tx, self.id).await?;
        for account in at_the_desk(&mut tx, self.id, self.sold, 1).await? {
            self.sold += 1;
            let number = (CHECKS + self.checks).to_string();
            self.checks += 1;
            sale(&mut tx, &club, account, line(SUMMER, 24_000, "lessons"), "check", Some(&number)).await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

/// In so many of the first months only one payer in four is billed.
const ONLY_SOME: u32 = 4;

/// One payout does not match: the first one after the last run whose money has arrived. That is on the fourth, or on a day
/// before it when something else happened then.
fn falls_short(day: Day) -> bool {
    let arrived = day.today >= month_of(day.today).0 + Days::new(3);
    (1..=3).contains(&day.since_billing()) && day.months_ago() == i32::from(!arrived)
}

/// What the bill was for whose check comes back.
const SUMMER: &str = "Swimming course, ten evenings";

/// Bills on an invoice that are not paid: how many days ago they were written, and what for. They have 14 days, so
/// they are 45, 20 and 5 days late.
const LATE: &[(i64, &[(&str, i64)])] = &[
    (59, &[("Personal training, ten hours", 85_000), ("Court hire for a tournament", 42_000)]),
    (34, &[("Pool hire for a birthday", 36_000), ("Personal training, five hours", 42_500), ("Locker for a year", 12_000)]),
    (19, &[("Swimming course, ten evenings", 24_000), ("Racket repair", 5_500), ("Personal training, ten hours", 85_000), ("Court hire", 18_000)]),
];

/// Members without a debt, others each time. The same ones in every demo.
async fn at_the_desk(tx: &mut PgConnection, club: Uuid, sold: usize, how_many: i64) -> Result<Vec<Uuid>> {
    Ok(sqlx::query_scalar(fixed(format!(
        "SELECT x.id FROM (SELECT a.id, row_number() OVER (ORDER BY {BY_NAME}) AS n FROM billing.account a WHERE a.club_id = $1 AND a.person_id IS NOT NULL AND a.collect = 'charge'
             AND EXISTS (SELECT 1 FROM memberships.membership s WHERE s.account_id = a.id AND s.state = 'active')) x
         WHERE NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = x.id AND state = 'open') AND NOT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = x.id AND state IN ('sent', 'unknown', 'pending'))
         ORDER BY md5(x.n || ' of ' || $2::bigint) LIMIT $3"
    )))
    .bind(club)
    .bind(sold as i64)
    .bind(how_many)
    .fetch_all(tx)
    .await?)
}

async fn sale(tx: &mut PgConnection, club: &Club, account: Uuid, what: Line, how: &str, number: Option<&str>) -> Result<()> {
    let actor = staff();
    let payer = hold(tx, account).await?;
    let new = New { lines: vec![what], due_on: None, period: None, run_id: None, taxed_on: club.today, actor: &actor };
    let made = issue(tx, club, &payer, new).await?;
    if made.open > 0 {
        let paid = ByHand { how, amount: made.open, invoice: Some(made.id), reference: number, received_on: None, cause: "staff" };
        by_hand(tx, club, &payer, &paid, &actor).await?;
    }
    Ok(())
}

/// Whoever is billed has a card.
async fn everybody_can_pay(tx: &mut PgConnection, club: Uuid) -> Result<()> {
    sqlx::query(fixed(format!(
        "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, is_default)
         SELECT gen_random_uuid(), id, 'demo', 'tok_demo_later_' || id, 'card', 'Visa ending ' || lpad((n * 37 % 10000)::text, 4, '0'), true
         FROM (SELECT a.id, row_number() OVER (ORDER BY {BY_NAME}) AS n FROM billing.account a WHERE a.club_id = $1 AND a.person_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM billing.payment_method WHERE account_id = a.id)) x"
    )))
    .bind(club)
    .execute(tx)
    .await?;
    Ok(())
}

/// How the cards behave when a month is billed. Each month others are out of money. In the last two some fail for good.
async fn cards(app: &App, club: Uuid, day: Day) -> Result<()> {
    let ago = day.months_ago();
    sqlx::query(fixed(format!(
        "UPDATE billing.payment_method m SET token_ref = m.token_ref || x.word, expires_on = CASE WHEN x.word = '_expired' THEN $3::date - 1 ELSE m.expires_on END FROM (
           SELECT m.id, CASE WHEN kind = 'bank' THEN CASE WHEN n IN (1 + $2 * 2, 2 + $2 * 2) THEN '_pending' END WHEN $2 = 1 AND n % 97 = 11 THEN '_stolen'
             WHEN $2 = 0 AND n % 53 = 31 THEN '_expired' WHEN n % 16 = (7 + $2 * 5) % 16 THEN '_declined' END AS word
           FROM (SELECT m.id, m.kind, m.token_ref, row_number() OVER (PARTITION BY m.kind ORDER BY {BY_NAME}, m.token_ref) AS n FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id
             WHERE a.club_id = $1 AND m.is_default AND EXISTS (SELECT 1 FROM memberships.membership s WHERE s.account_id = a.id AND s.state = 'active')) m
           WHERE token_ref !~ '_(pending|stolen|expired|declined)') x WHERE x.id = m.id AND x.word IS NOT NULL"
    )))
    .bind(club)
    .bind(ago)
    .bind(day.on)
    .execute(&app.pool)
    .await?;
    if ago == 0 {
        // Two people have no way to pay any more.
        sqlx::query(fixed(format!(
            "UPDATE billing.payment_method SET is_default = false, ended_at = now(), version = version + 1, updated_at = now() WHERE id IN (
               SELECT m.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.is_default AND m.token_ref !~ '_(pending|stolen|expired|declined)'
                 AND EXISTS (SELECT 1 FROM memberships.membership s WHERE s.account_id = a.id AND s.state = 'active' AND s.ends_on IS NULL) ORDER BY {BY_NAME} LIMIT 2)"
        )))
        .bind(club)
        .execute(&app.pool)
        .await?;
    }
    Ok(())
}

/// After three days half of the cards have money again, and after eight the others have been replaced. This month some stay as they are.
async fn paid_after_all(app: &App, club: Uuid, day: Day) -> Result<()> {
    // The last day on which a declined card is tried again.
    let late = day.since_billing() == 7;
    let declined: Vec<(Uuid, Uuid)> = sqlx::query_as(fixed(format!(
        "SELECT m.id, m.account_id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND m.is_default AND m.token_ref LIKE '%\\_declined' ORDER BY {BY_NAME}"
    )))
    .bind(club)
    .fetch_all(&app.pool)
    .await?;
    if late && day.months_ago() == 0 {
        return Ok(());
    }
    let mut tx = app.pool.begin().await?;
    for (n, (method, account)) in declined.into_iter().enumerate() {
        if !late && n % 2 == 0 {
            sqlx::query("UPDATE billing.payment_method SET token_ref = replace(token_ref, '_declined', '') WHERE id = $1")
                .bind(method)
                .execute(&mut *tx)
                .await?;
        } else if late {
            sqlx::query("UPDATE billing.payment_method SET is_default = false, ended_at = now(), version = version + 1, updated_at = now() WHERE id = $1")
                .bind(method)
                .execute(&mut *tx)
                .await?;
            let id = Uuid::now_v7();
            sqlx::query(
                "INSERT INTO billing.payment_method (id, account_id, provider, token_ref, kind, label, is_default, expires_on) VALUES ($1, $2, 'demo', 'tok_demo_new_' || $1::text, 'card', $3, true, $4)",
            )
            .bind(id)
            .bind(account)
            .bind(format!("Mastercard ending {:04}", (n * 731 + day.on.num_days_from_ce() as usize) % 10_000))
            .bind(month_of(day.on).0 + Months::new(37) - Days::new(1))
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

/// The bank says what became of the debits that were on their way. It sends the first one back.
async fn from_the_bank(app: &App, club: Uuid) -> Result<()> {
    let sent: Vec<(Uuid, Uuid, String, i64, String)> = sqlx::query_as(fixed(format!(
        "SELECT m.id, m.provider_account_id, m.provider_ref, m.amount_minor, m.currency::text FROM billing.payment m JOIN billing.account a ON a.id = m.account_id WHERE m.club_id = $1 AND m.how = 'bank' AND m.state = 'pending' ORDER BY {BY_NAME}"
    )))
    .bind(club)
    .fetch_all(&app.pool)
    .await?;
    for (n, (payment, account, provider_ref, amount_minor, currency)) in sent.into_iter().enumerate() {
        let outcome = if n == 0 {
            let text = "The bank sent it back. There was not enough money in the account.";
            Outcome::Declined { provider_ref: Some(provider_ref.clone()), code: "R01".into(), text: text.into() }
        } else {
            Outcome::Paid { provider_ref: provider_ref.clone(), amount_minor, currency }
        };
        let about = About::Charge { reference: Some(payment), provider_ref, outcome };
        payments::pretend_notice(app, account, &Notice { id: format!("bank:{payment}"), kind: "charge".into(), about, seen: Default::default() }).await?;
    }
    // From now on their debits go through at once.
    sqlx::query("UPDATE billing.payment_method m SET token_ref = replace(token_ref, '_pending', '') FROM billing.account a WHERE a.id = m.account_id AND a.club_id = $1 AND m.token_ref LIKE '%\\_pending'")
        .bind(club)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Bills with 14 days to pay, for people who pay on an invoice and have not done so.
async fn on_an_invoice(app: &App, id: Uuid, what: &[(&str, i64)]) -> Result<()> {
    let actor = staff();
    let mut tx = app.pool.begin().await?;
    let club = settings::club(&mut tx, id).await?;
    let who: Vec<Uuid> = sqlx::query_scalar(fixed(format!(
        "SELECT a.id FROM billing.account a WHERE a.club_id = $1 AND a.person_id IS NOT NULL AND a.collect = 'charge' AND NOT EXISTS (SELECT 1 FROM billing.invoice WHERE account_id = a.id AND run_id IS NOT NULL)
           AND EXISTS (SELECT 1 FROM memberships.membership s WHERE s.account_id = a.id AND s.state = 'active')
           AND NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id AND state = 'open') ORDER BY {BY_NAME} LIMIT $2"
    )))
    .bind(id)
    .bind(what.len() as i64)
    .fetch_all(&mut *tx)
    .await?;
    for (account, (what, amount)) in who.into_iter().zip(what) {
        sqlx::query("UPDATE billing.account SET collect = 'invoice', version = version + 1 WHERE id = $1").bind(account).execute(&mut *tx).await?;
        let payer = hold(&mut tx, account).await?;
        let due_on = Some(club.today + Days::new(14));
        let new = New { lines: vec![line(what, *amount, "other_income")], due_on, period: None, run_id: None, taxed_on: club.today, actor: &actor };
        issue(&mut tx, &club, &payer, new).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The bank did not pay a check, so it comes off what was paid and is owed again.
async fn the_check_came_back(app: &App, club: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let paid: Option<Uuid> = sqlx::query_scalar(
        "SELECT p.id FROM billing.payment p JOIN billing.invoice_line l ON l.invoice_id = p.invoice_id WHERE p.club_id = $1 AND p.how = 'check' AND l.description = $2 ORDER BY p.id DESC LIMIT 1",
    )
    .bind(club)
    .bind(SUMMER)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(paid) = paid {
        let (payer, pay) = payments::held(&mut tx, paid).await?;
        give_back(&mut tx, &payer, &pay, (pay.amount_minor, false), "The bank returned the check. There was not enough money in the account.", &staff())
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// A card payment of the last run that is still whole.
async fn by_card(tx: &mut PgConnection, club: Uuid, nth: i64) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(fixed(format!(
        "SELECT p.id FROM billing.payment p JOIN billing.account a ON a.id = p.account_id JOIN billing.run_item i ON i.id = p.run_item_id WHERE p.club_id = $1 AND p.how = 'card' AND p.state = 'paid'
           AND i.run_id = (SELECT id FROM billing.run WHERE club_id = $1 AND state = 'done' ORDER BY period_start DESC LIMIT 1)
           AND NOT EXISTS (SELECT 1 FROM billing.dispute WHERE payment_id = p.id) AND NOT EXISTS (SELECT 1 FROM billing.refund WHERE payment_id = p.id) ORDER BY {BY_NAME}, p.amount_minor OFFSET $2 LIMIT 1"
    )))
    .bind(club)
    .bind(nth)
    .fetch_optional(tx)
    .await?)
}

async fn a_refund(app: &App, club: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let mut ask = None;
    if let Some(paid) = by_card(&mut tx, club, 12).await? {
        let (payer, pay) = payments::held(&mut tx, paid).await?;
        ask = give_back(&mut tx, &payer, &pay, (2_500, true), "The pool was closed for a week", &staff()).await?;
    }
    tx.commit().await?;
    if let Some(ask) = ask {
        payments::send(app, ask).await?;
    }
    Ok(())
}

/// Somebody asks their bank to take a payment back, or the bank decides about it.
async fn disputed(app: &App, club: Uuid, state: &str, days_to_answer: Option<i64>) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let payment = if state == "open" {
        by_card(&mut tx, club, 17).await?
    } else {
        sqlx::query_scalar(
            "SELECT p.id FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1 AND d.state = 'open' ORDER BY d.id LIMIT 1",
        )
        .bind(club)
        .fetch_optional(&mut *tx)
        .await?
    };
    let Some(payment) = payment else { return Ok(()) };
    let (account, payment_ref, amount_minor): (Uuid, String, i64) =
        sqlx::query_as("SELECT provider_account_id, provider_ref, taken_minor FROM billing.payment WHERE id = $1").bind(payment).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    let about = About::Dispute {
        payment_ref,
        provider_ref: format!("demo_dispute_{}", payment.simple()),
        amount_minor,
        state: state.into(),
        reason: Some("The card holder does not recognise the payment.".into()),
        code: Some("10.4".into()),
        answer_by: days_to_answer.map(|n| Utc::now() + Days::new(n as u64)),
    };
    payments::pretend_notice(app, account, &Notice { id: format!("dispute:{state}:{payment}"), kind: "dispute".into(), about, seen: Default::default() }).await
}

/// Two charges from today: the bank has not said yet whether the first went through, and nobody has heard about the second.
/// On the first of a month few people are left who were not charged that day, so this takes the last of up to twelve.
async fn still_open(app: &App, id: Uuid) -> Result<()> {
    let actor = staff();
    let mut tx = app.pool.begin().await?;
    let club = settings::club(&mut tx, id).await?;
    let mut asks = Vec::new();
    for (kind, word) in [("bank", "_pending"), ("card", "_silent")] {
        let method: Option<(Uuid, Uuid)> = sqlx::query_as(fixed(format!(
            "SELECT id, account_id FROM (SELECT m.id, m.account_id, row_number() OVER (ORDER BY {BY_NAME}) AS n FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1 AND a.person_id IS NOT NULL AND a.collect = 'charge' AND m.is_default AND m.kind = $2
               AND m.token_ref !~ '_(pending|stolen|expired|declined)' AND coalesce(m.expires_on >= $3, true) AND NOT EXISTS (SELECT 1 FROM billing.debt_case WHERE account_id = a.id)
               AND NOT EXISTS (SELECT 1 FROM billing.payment WHERE account_id = a.id AND (state IN ('sent', 'unknown', 'pending') OR tried_on = $3))
               AND EXISTS (SELECT 1 FROM memberships.membership s WHERE s.account_id = a.id AND s.state = 'active')) x WHERE n <= 12 ORDER BY n DESC LIMIT 1"
        )))
        .bind(id)
        .bind(kind)
        .bind(club.today)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((method, account)) = method else { continue };
        sqlx::query("UPDATE billing.payment_method SET token_ref = token_ref || $2 WHERE id = $1").bind(method).bind(word).execute(&mut *tx).await?;
        let payer = hold(&mut tx, account).await?;
        let new = New {
            lines: vec![line("Locker for a year", 12_000, "other_income")],
            due_on: None,
            period: None,
            run_id: None,
            taxed_on: club.today,
            actor: &actor,
        };
        let made = issue(&mut tx, &club, &payer, new).await?;
        let want = Want { amount: made.open, invoice: Some(made.id), run_item: None, cause: "staff", method: None, actor: &actor };
        if let Began::Asked(_, ask) = begin_charge(app, &mut tx, &payer, want).await? {
            asks.push(*ask);
        }
    }
    tx.commit().await?;
    for ask in asks {
        payments::send(app, ask).await?;
    }
    Ok(())
}

/// Companies send a wire for each bill that is due by now or in the next days.
async fn companies_pay(app: &App, id: Uuid) -> Result<()> {
    let actor = staff();
    let mut tx = app.pool.begin().await?;
    let club = settings::club(&mut tx, id).await?;
    let due: Vec<(Uuid, Uuid, i64, String)> = sqlx::query_as(
        "SELECT a.id, i.id, i.open_minor, k.name FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id JOIN people.company k ON k.id = a.company_id
         WHERE a.club_id = $1 AND i.kind = 'invoice' AND i.open_minor > 0 AND i.due_on <= $2 ORDER BY k.name, i.number",
    )
    .bind(id)
    .bind(club.today + Days::new(3))
    .fetch_all(&mut *tx)
    .await?;
    for (account, invoice, amount, name) in due {
        let payer = hold(&mut tx, account).await?;
        let paid = ByHand { how: "wire", amount, invoice: Some(invoice), reference: Some(&name), received_on: None, cause: "staff" };
        by_hand(&mut tx, &club, &payer, &paid, &actor).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// A wire that says who sent it and not what for: what Lantern and Sons still owe.
async fn a_wire(app: &App, id: Uuid) -> Result<()> {
    let (actor, deposit) = (staff(), Uuid::now_v7());
    let mut tx = app.pool.begin().await?;
    let club = settings::club(&mut tx, id).await?;
    let owed: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(i.open_minor), 0)::bigint FROM billing.invoice_standing i JOIN billing.account a ON a.id = i.account_id JOIN people.company k ON k.id = a.company_id
         WHERE a.club_id = $1 AND k.name = 'Lantern and Sons'",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    let amount = if owed > 0 { owed } else { 77_400 };
    sqlx::query("INSERT INTO billing.deposit (id, club_id, kind, amount_minor, currency, received_on, reference, state, actor) VALUES ($1, $2, 'wire', $6, $3, $4, 'Lantern and Sons', 'waiting', $5)")
        .bind(deposit)
        .bind(id)
        .bind(&club.currency)
        .bind(club.today)
        .bind(&actor)
        .bind(amount)
        .execute(&mut *tx)
        .await?;
    let p = ledger::Post { club: id, kind: "deposit", source: deposit, on: club.today, currency: &club.currency, memo: "Deposit at the bank", actor: &actor };
    ledger::post(&mut tx, p, &[("bank", None, amount), ("unmatched", None, -amount)]).await?;
    tx.commit().await?;
    Ok(())
}

/// The provider pays out all it took on the days before. False when there was nothing.
async fn payout(app: &App, id: Uuid, falls_short: bool) -> Result<bool> {
    let mut tx = app.pool.begin().await?;
    let club = settings::club(&mut tx, id).await?;
    let provider: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE club_id = $1 AND provider = 'demo'").bind(id).fetch_one(&mut *tx).await?;
    let taken: Vec<(String, i64)> = sqlx::query_as(fixed(format!(
        "SELECT m.provider_ref, m.taken_minor FROM billing.not_banked b JOIN billing.payment m ON m.id = b.payment_id JOIN billing.account a ON a.id = m.account_id
         WHERE b.provider_account_id = $1 AND b.by_card AND b.taken_on < $2 ORDER BY {BY_NAME}, m.taken_minor, m.id"
    )))
    .bind(provider)
    .bind(club.today)
    .fetch_all(&mut *tx)
    .await?;
    if taken.is_empty() {
        return Ok(false);
    }
    let mut lines: Vec<PayoutLine> = taken
        .into_iter()
        .enumerate()
        .map(|(n, (provider_ref, amount))| PayoutLine {
            what: None,
            line_ref: provider_ref.clone(),
            kind: "payment".into(),
            provider_ref: Some(provider_ref),
            payment_ref: None,
            gross_minor: if falls_short && n == 12 { amount - 500 } else { amount },
            fee_minor: harbor_core::tax::part(amount, 26, 1000) + 10,
        })
        .collect();
    if falls_short {
        lines.push(PayoutLine {
            what: None,
            line_ref: "terminal_0041".into(),
            kind: "payment".into(),
            provider_ref: Some("terminal_0041".into()),
            payment_ref: None,
            gross_minor: 4_200,
            fee_minor: 119,
        });
    }
    let net_minor = lines.iter().map(|l| l.gross_minor - l.fee_minor).sum();
    let number: i64 = sqlx::query_scalar("SELECT count(*) FROM billing.payout WHERE provider_account_id = $1").bind(provider).fetch_one(&mut *tx).await?;
    let sent = Payout { provider_ref: format!("demo_po_{:04}", number + 1), arrived_on: club.today, net_minor, currency: club.currency.clone(), lines };
    matching::arrived(&mut tx, provider, &[sent], None).await?;
    tx.commit().await?;
    Ok(true)
}

/// Two people have agreed on a later day, and the office asks to give up on one debt.
async fn who_owes(app: &App, id: Uuid) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let club = settings::club(&mut tx, id).await?;
    let owing: Vec<(Uuid, i64)> = sqlx::query_as(fixed(format!(
        "SELECT c.id, billing.overdue(c.account_id, $2) FROM billing.debt_case c JOIN billing.account a ON a.id = c.account_id WHERE c.club_id = $1 AND c.state = 'open' ORDER BY c.opened_on, {BY_NAME}"
    )))
    .bind(id)
    .bind(club.today + Days::new(1))
    .fetch_all(&mut *tx)
    .await?;
    for (n, (case, due)) in owing.iter().enumerate().filter(|o| o.1.1 > 0) {
        if n == 1 {
            sqlx::query("INSERT INTO billing.write_off (id, case_id, amount_minor, currency, reason, asked_by) VALUES ($1, $2, $3, $4, 'Moved abroad and cannot be reached', $5)")
                .bind(Uuid::now_v7())
                .bind(case)
                .bind(due)
                .bind(&club.currency)
                .bind(json!({ "kind": "staff", "name": "Omar Haddad" }))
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
