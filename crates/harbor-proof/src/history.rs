//! Everything a payer was billed and paid, in the order it happened, for whoever has to find out why
//! a story failed.

use std::fmt::Write;

use anyhow::Result;
use chrono::{DateTime, Utc};
use sqlx::{Connection, FromRow, PgConnection};

use crate::bank::{Book, Charge};

pub(crate) struct Whose {
    pub name: String,
    pub shopper: String,
    pub account: String,
}

#[derive(FromRow)]
struct Asked {
    id: String,
    created_at: DateTime<Utc>,
    cause: String,
    how: String,
    amount_minor: i64,
    /// The bill it was asked for.
    bill: Option<String>,
    state: String,
    settled_at: Option<DateTime<Utc>>,
    provider_ref: Option<String>,
    note: Option<String>,
    /// The bills it was put against.
    paid: Option<String>,
}

fn money(minor: i64) -> String {
    format!("{}{}.{:02}", if minor < 0 { "-" } else { "" }, minor.abs() / 100, minor.abs() % 100)
}

fn moment(at: DateTime<Utc>) -> String {
    at.format("%m-%d %H:%M:%S%.3f").to_string()
}

fn by(cause: &str, how: &str) -> String {
    match (cause, how) {
        ("run", _) => "the run".into(),
        ("retry", _) => "a step about the debt".into(),
        ("installment", _) => "a part that was due".into(),
        ("link", _) => "a page".into(),
        ("desk", _) => "a card reader".into(),
        ("staff", "card" | "bank") => "the desk, on file".into(),
        ("member", "card" | "bank") => "the member, on file".into(),
        (cause, how) => format!("{cause}, {how}"),
    }
}

fn at_the_provider(c: &Charge) -> String {
    format!("{:?} {} on {} as {} at {}", c.state, money(c.amount), c.token, c.psp, moment(c.at))
}

fn is_of(c: &Charge, p: &Asked) -> bool {
    c.reference == p.id || p.provider_ref.as_ref() == Some(&c.psp)
}

fn line(p: &Asked, book: &Book) -> String {
    let mut said = format!("{} asked for by {}", money(p.amount_minor), by(&p.cause, &p.how));
    if let Some(bill) = &p.bill {
        let _ = write!(said, " for bill {bill}");
    }
    let _ = write!(said, ". Harbor: {}", p.state);
    if let Some(at) = p.settled_at {
        let _ = write!(said, " at {}", moment(at));
    }
    if let Some(paid) = &p.paid {
        let _ = write!(said, ", put on {paid}");
    }
    if let Some(note) = &p.note {
        let _ = write!(said, " ({note})");
    }
    if matches!(p.how.as_str(), "card" | "bank") {
        let there: Vec<String> = book.charges.iter().filter(|c| is_of(c, p)).map(at_the_provider).collect();
        let _ = write!(said, ". Provider: {}", if there.is_empty() { "nothing".into() } else { there.join(", ") });
    }
    said
}

/// When a record got its number, which begins with the time. A failure from before an update is dated back
/// to when it happened, so its own date does not say when somebody read it.
fn numbered_at(id: &str) -> Option<DateTime<Utc>> {
    let digits: String = id.chars().filter(|c| *c != '-').take(12).collect();
    DateTime::from_timestamp_millis(i64::from_str_radix(&digits, 16).ok()?)
}

/// When Harbor wrote down why payments of this payer failed. The release from before keeps none of that.
async fn why_they_failed(db: &mut PgConnection, account: &str) -> Result<Vec<(DateTime<Utc>, String)>> {
    let (kept,): (bool,) = sqlx::query_as("SELECT to_regclass('billing.payment_failure') IS NOT NULL").fetch_one(&mut *db).await?;
    if !kept {
        return Ok(Vec::new());
    }
    let read: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT f.id::text, f.cause, f.next, p.amount_minor FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE f.account_id = $1::uuid",
    )
    .bind(account)
    .fetch_all(&mut *db)
    .await?;
    Ok(read
        .into_iter()
        .filter_map(|(id, cause, next, amount)| Some((numbered_at(&id)?, format!("Harbor wrote down why the {} failed: {cause}, {next}", money(amount)))))
        .collect())
}

/// Says it for each of these payers. It connects by itself, since the story it is about may be over.
pub(crate) async fn told(database: &str, provider: &str, whose: &[Whose]) -> Result<String> {
    let book: Book = reqwest::get(format!("{provider}/bank/book")).await?.json().await?;
    let mut db = PgConnection::connect(database).await?;
    let mut out = String::new();
    for w in whose {
        let mut lines: Vec<(DateTime<Utc>, String)> = Vec::new();
        let bills: Vec<(DateTime<Utc>, String, i64)> =
            sqlx::query_as("SELECT created_at, replace(kind, '_', ' ') || ' ' || number, total_minor FROM billing.invoice WHERE account_id = $1::uuid")
                .bind(&w.account)
                .fetch_all(&mut db)
                .await?;
        lines.extend(bills.into_iter().map(|(at, what, total)| (at, format!("{what} over {}", money(total)))));
        let payments: Vec<Asked> = sqlx::query_as(
            "SELECT p.id::text AS id, p.created_at, p.cause, p.how, p.amount_minor, i.number::text AS bill, p.state, p.settled_at, p.provider_ref, coalesce(p.look, p.decline_text) AS note,
               (SELECT string_agg('bill ' || b.number || ' ' || round(s.amount_minor / 100.0, 2), ', ' ORDER BY s.created_at) FROM billing.settlement s
                JOIN billing.invoice b ON b.id = s.invoice_id WHERE s.source_id = p.id) AS paid
             FROM billing.payment p LEFT JOIN billing.invoice i ON i.id = p.invoice_id WHERE p.account_id = $1::uuid AND p.cause <> 'history'",
        )
        .bind(&w.account)
        .fetch_all(&mut db)
        .await?;
        lines.extend(payments.iter().map(|p| (p.created_at, line(p, &book))));
        lines.extend(why_they_failed(&mut db, &w.account).await?);
        let ended: Vec<(DateTime<Utc>, String, i64, Option<String>)> = sqlx::query_as(
            "SELECT r.settled_at, r.state, r.amount_minor, r.provider_ref FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id
             WHERE p.account_id = $1::uuid AND r.settled_at IS NOT NULL",
        )
        .bind(&w.account)
        .fetch_all(&mut db)
        .await?;
        lines.extend(ended.into_iter().map(|(at, state, amount, psp)| {
            (at, format!("Harbor wrote down last that the refund {} of {} is {state}", psp.unwrap_or_default(), money(amount)))
        }));
        let theirs = |c: &Charge| c.shopper == w.shopper || payments.iter().any(|p| is_of(c, p));
        for c in book.charges.iter().filter(|c| theirs(c)) {
            if !payments.iter().any(|p| is_of(c, p)) {
                lines.push((c.at, format!("no payment of Harbor's. Provider: {}", at_the_provider(c))));
            }
            let notices: Vec<(DateTime<Utc>, String)> = sqlx::query_as(
                "SELECT received_at, 'Harbor took in the notice ' || notice_id || ': ' || outcome FROM billing.provider_notice
                 WHERE position($1 IN notice_id) > 0 OR position($1 IN coalesce(about::text, '')) > 0",
            )
            .bind(&c.psp)
            .fetch_all(&mut db)
            .await?;
            lines.extend(notices);
            let back = book.refunds.iter().filter(|r| r.payment == c.psp);
            lines.extend(back.clone().map(|r| (r.at, format!("{} of {} given back as {}: {:?}", money(r.amount), r.payment, r.psp, r.state))));
            lines.extend(back.filter_map(|r| Some((r.back_at?, format!("the bank sent the {} of {} back to the club", money(r.amount), r.psp)))));
            for d in book.disputes.iter().filter(|d| d.payment == c.psp) {
                let has = if d.withdrawn { "the bank" } else { "the club" };
                lines.push((d.at, format!("{} of {} disputed, and {has} has the money today", money(d.amount), d.payment)));
            }
        }
        lines.sort();
        if !lines.is_empty() {
            let _ = writeln!(out, "What {} was billed and paid:", w.name);
        }
        for (at, what) in lines {
            let _ = writeln!(out, "  {} {what}", moment(at));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_says_when_it_was_given() {
        let at = numbered_at("017f22e2-79b0-7cc3-98c4-dc0c0c07398f").unwrap();
        assert_eq!(at.to_rfc3339(), "2022-02-22T19:22:22+00:00");
        assert_eq!(numbered_at("no number"), None);
    }
}
