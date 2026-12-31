//! Every payment in one long list, found by whatever somebody has in hand: a sum, a day, the last four digits of a card, the
//! number of an invoice, a number of the provider or of a payout, a name. Several words narrow it down.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use axum::Json;
use axum::extract::State;
use chrono::{Datelike, Months, NaiveDate, Utc};
use futures_util::future::BoxFuture;
use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, Postgres, QueryBuilder};
use utoipa::ToSchema;
use uuid::Uuid;

use super::desk::Sight;
use super::payments::{PaymentRow, rows, standing, to_look_at, twice};
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Problem, Result};
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace, Own};
use crate::people::like;

const WAYS: &[&str] = &["card", "bank", "cash", "check", "wire"];
const STATES: &[&str] = &["paid", "refunded", "taken_back", "declined", "open", "look"];

/// The day on the clock of the club.
macro_rules! on {
    () => {
        "(SELECT platform.local(r.created_at, zone_moments, zone_offsets)::date FROM platform.club WHERE id = r.club_id)"
    };
}
macro_rules! refunds {
    () => {
        "(SELECT 1 FROM billing.refund f WHERE f.payment_id = r.id AND f.state <> 'failed')"
    };
}
macro_rules! taken_back {
    () => {
        "(SELECT 1 FROM billing.dispute d WHERE d.payment_id = r.id AND (d.state = 'open' OR d.state = 'lost' AND d.counted_minor > 0))"
    };
}

/// What `standing` calls paid and refunded, for one of them alone.
const ALONE: &[(&str, &str)] = &[
    ("paid", concat!("r.state = 'paid' AND NOT EXISTS ", refunds!(), " AND NOT EXISTS ", taken_back!())),
    ("refunded", concat!("r.state = 'paid' AND EXISTS ", refunds!(), " AND NOT EXISTS ", taken_back!())),
];

/// Written once, because how long an answer may take is part of what has to be looked at.
static PAYMENTS: LazyLock<List> = LazyLock::new(|| {
    // Each is looked for from the side with the fewest rows, and then it is what the row says of it.
    let now = standing("r");
    let of = |status: &str, these: &str, words: &str| format!("('{status}' = ANY({{}}) AND {these} AND {now} IN ({words}))");
    let among = |ids: &str| format!("r.id = ANY(ARRAY(SELECT payment_id FROM {ids}))");
    let states = [
        // Asked the other way round, because the database guesses that few rows are what a word says and most rows are not.
        format!("('paid' = ANY({{}}) AND r.state = 'paid' AND NOT ({now} IN ('not_collected', 'disputed', 'taken_back', 'refunded', 'partly_refunded')))"),
        of("refunded", &among("billing.refund WHERE state <> 'failed'"), "'refunded', 'partly_refunded'"),
        of("taken_back", &among("billing.dispute WHERE state <> 'won'"), "'disputed', 'taken_back'"),
        "('declined' = ANY({}) AND r.state IN ('declined', 'missed'))".into(),
        format!(
            "('open' = ANY({{}}) AND (r.state IN ('sent', 'unknown', 'pending') OR {}))",
            among("billing.dispute WHERE state = 'open' AND provider_ref LIKE 'capture:%'")
        ),
        format!("('look' = ANY({{}}) AND r.id = ANY(ARRAY({})))", to_look_at("({at}::uuid[] IS NULL OR p.club_id = ANY({at}))")),
    ]
    .join(" OR ");
    // The same as `twice_minor` of the row, so that what waits for a decision can stand first.
    let first: &str = String::leak(format!("(SELECT CASE WHEN {} IS NULL THEN '' ELSE 'twice' END FROM billing.payment p WHERE p.id = r.id)", twice()));
    List {
        name: "payments",
        from: "billing.payment r {sample}",
        mine: "r.club_id = ANY({})",
        at: "r.club_id = ANY({})",
        many: None,
        // The words are read below.
        search: "false",
        short: "",
        fields: Vec::leak(vec![
            Field::new("on", Holds::Moment).is("r.created_at").local(on!()).sort(&["r.created_at"]),
            Field::new("paid_twice", Holds::Text).sort(Vec::leak(vec![first])),
            Field::new("status", Holds::OneOf(STATES)).is(String::leak(states)).alone(ALONE),
            Field::new("club_id", Holds::Id).is("r.club_id = ANY({})"),
            Field::new("how", Holds::OneOf(WAYS)).is("r.how = ANY({})"),
            Field::new("amount", Holds::Money).is("coalesce(r.taken_minor, r.amount_minor)").within("r.currency = {currency}"),
        ]),
        usual: "-on",
        sums: &[],
    }
});

/// What one word can be.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Means {
    Amount(i64),
    Day(NaiveDate),
    LastFour(String),
    Invoice(String, i64),
    Reference(String),
    Name(String),
}

impl Means {
    /// The payments it fits. `clubs` is null for every club.
    fn push(&self, sql: &mut QueryBuilder<Postgres>, clubs: &Option<Vec<Uuid>>) {
        match self {
            Means::Amount(minor) => {
                sql.push("coalesce(r.taken_minor, r.amount_minor) = ").push_bind(*minor);
            }
            Means::Day(day) => {
                sql.push("(r.created_at >= ").push_bind(*day).push("::date - 1 AND r.created_at < ").push_bind(*day);
                sql.push(concat!("::date + 2 AND ", on!(), " = ")).push_bind(*day).push(")");
            }
            // The payer comes first, because a payment has an index by payer and none by card.
            Means::LastFour(digits) => {
                let cards = "FROM billing.payment_method WHERE right(label, 4) = ";
                sql.push(format!("(r.account_id = ANY(ARRAY(SELECT account_id {cards}")).push_bind(digits.clone());
                sql.push(format!(")) AND r.method_id = ANY(ARRAY(SELECT id {cards}")).push_bind(digits.clone()).push(")))");
            }
            Means::Invoice(prefix, number) => {
                let these = |sql: &mut QueryBuilder<Postgres>, what: &str| {
                    sql.push(format!(
                        "ARRAY(SELECT i.{what} FROM platform.club c JOIN billing.invoice i ON i.club_id = c.id AND i.kind = 'invoice' AND i.number = "
                    ))
                    .push_bind(*number);
                    sql.push(" WHERE (").push_bind(clubs.clone()).push("::uuid[] IS NULL OR c.id = ANY(").push_bind(clubs.clone());
                    sql.push(")) AND (lower(i.prefix) = ").push_bind(prefix.clone()).push(" OR ").push_bind(prefix.clone()).push(" = ''))");
                };
                sql.push("(r.account_id = ANY(");
                these(sql, "account_id");
                sql.push(") AND (r.invoice_id = ANY(");
                these(sql, "id");
                sql.push(") OR r.id = ANY(ARRAY(SELECT source_id FROM billing.settlement WHERE invoice_id = ANY(");
                these(sql, "id");
                sql.push(")))))");
            }
            Means::Reference(text) => {
                sql.push("r.id = ANY(ARRAY(SELECT id FROM billing.payment WHERE provider = ANY(ARRAY(SELECT DISTINCT provider FROM billing.provider_account)) AND provider_ref = ")
                    .push_bind(text.clone());
                sql.push(" UNION SELECT id FROM billing.payment WHERE reference IS NOT NULL AND lower(reference) = ").push_bind(text.to_lowercase());
                sql.push(" UNION SELECT payment_id FROM billing.refund WHERE provider_ref = ").push_bind(text.clone());
                sql.push(" UNION SELECT payment_id FROM billing.dispute WHERE provider_ref = ").push_bind(text.clone());
                sql.push(" UNION SELECT coalesce(l.payment_id, f.payment_id) FROM billing.payout o JOIN billing.payout_line l ON l.payout_id = o.id LEFT JOIN billing.refund f ON f.id = l.refund_id WHERE o.provider_ref = ")
                    .push_bind(text.clone())
                    .push("))");
            }
            Means::Name(text) => names(sql, &[text]),
        }
    }
}

/// The payments of whoever has all these words.
fn names(sql: &mut QueryBuilder<Postgres>, words: &[&String]) {
    let all = |sql: &mut QueryBuilder<Postgres>, what: &str| {
        for (n, word) in words.iter().enumerate() {
            sql.push(if n > 0 { " AND " } else { "" }).push(what).push(" LIKE ").push_bind(like(word));
        }
    };
    sql.push("r.account_id = ANY(ARRAY(SELECT a.id FROM people.listed n JOIN billing.account a ON a.person_id = n.id WHERE ");
    all(sql, "n.words");
    sql.push(" UNION SELECT a.id FROM people.company n JOIN billing.account a ON a.company_id = n.id WHERE ");
    all(sql, "lower(n.name)");
    sql.push("))");
}

/// Several words that can be names are looked for in one payer, because each by itself can fit many thousands. One of them can
/// also be a reference, and then the others have to fit that payment.
fn named(words: Vec<Vec<Means>>, clubs: Option<Vec<Uuid>>) -> Own {
    Arc::new(move |sql| {
        let name = |means: &[Means]| means.iter().find_map(|m| if let Means::Name(text) = m { Some(text.clone()) } else { None }).unwrap_or_default();
        let all: Vec<String> = words.iter().map(|w| name(w)).collect();
        names(sql, &all.iter().collect::<Vec<_>>());
        for (n, one) in words.iter().enumerate() {
            for means in one.iter().filter(|m| !matches!(m, Means::Name(_))) {
                sql.push(" OR (");
                means.push(sql, &clubs);
                for (_, other) in words.iter().enumerate().filter(|(i, _)| *i != n) {
                    sql.push(" AND (EXISTS (SELECT 1 FROM billing.account a LEFT JOIN people.listed n ON n.id = a.person_id LEFT JOIN people.company c ON c.id = a.company_id WHERE a.id = r.account_id AND (n.words LIKE ")
                        .push_bind(like(&name(other)));
                    sql.push(" OR lower(c.name) LIKE ").push_bind(like(&name(other))).push("))");
                    for means in other.iter().filter(|m| !matches!(m, Means::Name(_))) {
                        sql.push(" OR ");
                        means.push(sql, &clubs);
                    }
                    sql.push(")");
                }
                sql.push(")");
            }
        }
    })
}

/// A payment fits a word when it fits one of the things the word can be.
fn word(means: Vec<Means>, clubs: Option<Vec<Uuid>>) -> Own {
    Arc::new(move |sql| {
        if means.is_empty() {
            sql.push("false");
        }
        for (n, one) in means.iter().enumerate() {
            sql.push(if n > 0 { " OR " } else { "" });
            one.push(sql, &clubs);
        }
    })
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month(word: &str) -> Option<u32> {
    let w = word.trim_end_matches(['.', ',']).to_lowercase();
    let n = MONTHS.iter().position(|m| w.starts_with(m))?;
    let whole = chrono::Month::try_from(n as u8 + 1).ok()?.name().to_lowercase();
    (whole.starts_with(&w)).then_some(n as u32 + 1)
}

fn day_of_month(word: &str) -> Option<u32> {
    word.trim_end_matches(['.', ',']).parse().ok().filter(|d| (1..=31).contains(d))
}

/// A day at the beginning of these words, and how many of them it takes. Without a year it is the last one there was.
fn day(words: &[&str], today: NaiveDate) -> Option<(NaiveDate, usize)> {
    if let Ok(day) = words.first()?.parse::<NaiveDate>() {
        return Some((day, 1));
    }
    let second = words.get(1)?;
    let (d, m) = match (day_of_month(words[0]), month(second)) {
        (Some(d), Some(m)) => (d, m),
        _ => (day_of_month(second)?, month(words[0])?),
    };
    if let Some(year) = words.get(2).and_then(|y| y.parse::<i32>().ok()).filter(|y| (2000..2100).contains(y)) {
        return Some((NaiveDate::from_ymd_opt(year, m, d)?, 3));
    }
    let this = NaiveDate::from_ymd_opt(today.year(), m, d).or_else(|| NaiveDate::from_ymd_opt(today.year() - 1, m, d))?;
    Some((if this > today { this - Months::new(12) } else { this }, 2))
}

/// A sum in minor units. `129` is 129.00.
fn amount(word: &str) -> Option<i64> {
    let text = word.trim_start_matches(['$', '€', '£']).replace(',', "");
    let (whole, part) = text.split_once('.').unwrap_or((&text, "00"));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    (digits(whole) && whole.len() <= 9 && part.len() == 2 && digits(part)).then(|| format!("{whole}{part}").parse().ok()).flatten()
}

fn meanings(word: &str) -> Vec<Means> {
    let mut out = Vec::new();
    let all_digits = word.bytes().all(|b| b.is_ascii_digit());
    if let Some(minor) = amount(word).filter(|a| *a > 0) {
        out.push(Means::Amount(minor));
    }
    if all_digits && word.len() == 4 {
        out.push(Means::LastFour(word.into()));
    }
    let number: String = word.chars().rev().take_while(char::is_ascii_digit).collect::<Vec<_>>().into_iter().rev().collect();
    let prefix = &word[..word.len() - number.len()];
    if (1..=9).contains(&number.len()) && prefix.len() <= 12 && !word.starts_with(['$', '€', '£']) && !prefix.contains(['.', ',', '_']) {
        out.extend(number.parse().ok().map(|n| Means::Invoice(prefix.to_lowercase(), n)));
    }
    if word.len() >= 4 {
        out.push(Means::Reference(word.into()));
    }
    if word.chars().filter(|c| c.is_alphabetic()).count() >= 2 && !word.contains(['_', '.']) && !word.chars().any(|c| c.is_ascii_digit()) {
        out.push(Means::Name(word.to_lowercase()));
    }
    out
}

/// What was typed, word by word. A word that cannot be anything a payment has means nothing, and then no payment fits.
fn understand(text: &str, today: NaiveDate) -> Vec<(String, Vec<Means>)> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < words.len() {
        if let Some((day, n)) = day(&words[at..], today) {
            out.push((words[at..at + n].join(" "), vec![Means::Day(day)]));
            at += n;
            continue;
        }
        out.push((words[at].to_string(), meanings(words[at])));
        at += 1;
    }
    out
}

#[derive(Serialize, ToSchema)]
pub struct ListedPayments {
    pub rows: Vec<PaymentRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

async fn asked(app: &App, caller: &Caller, ask: &Ask) -> Result<Asked> {
    let mine = caller.clubs("billing.read")?;
    let mut db = app.pool.acquire().await?;
    let words = match ask.search.as_deref() {
        None => None,
        Some(text) => Some(own(&mut db, text, &mine).await?),
    };
    PAYMENTS.read_with(&mut db, ask, mine, words).await
}

pub(crate) fn list() -> &'static List {
    &PAYMENTS
}

/// What each word of a search can be, for the clubs somebody sees.
pub(crate) fn own<'a>(db: &'a mut PgConnection, text: &'a str, mine: &'a Option<Vec<Uuid>>) -> BoxFuture<'a, Result<Vec<Own>>> {
    Box::pin(async move {
        let today = sqlx::query_scalar("SELECT coalesce(max(platform.today(id)), platform.today(NULL)) FROM platform.club").fetch_one(db).await?;
        let text: Vec<&str> = text.split_whitespace().take(9).collect();
        let words = understand(&text.join(" "), today).into_iter().map(|(_, means)| means);
        let (mut names, others): (Vec<_>, Vec<_>) = words.partition(|means| means.iter().any(|m| matches!(m, Means::Name(_))));
        let mut own: Vec<Own> = others.into_iter().map(|means| word(means, mine.clone())).collect();
        match names.len() {
            0 => {}
            1 => own.extend(names.pop().map(|means| word(means, mine.clone()))),
            _ => own.push(named(names, mine.clone())),
        }
        Ok(own)
    })
}

async fn listed(db: &mut PgConnection, caller: &Caller, ids: &[Uuid]) -> Result<Vec<PaymentRow>> {
    let found: Vec<PaymentRow> =
        sqlx::query_as(fixed(format!("{} WHERE p.id = ANY($1) ORDER BY array_position($1, p.id)", rows()))).bind(ids).fetch_all(db).await?;
    let (now, sight) = (Utc::now(), Sight::of(caller));
    Ok(found.into_iter().map(|p| sight.row(p.told_at(now))).collect())
}

/// The same for a file, with the day on the clock of the club.
pub(crate) async fn rows_in_words(db: &mut PgConnection, caller: &Caller, ids: &[Uuid]) -> Result<Vec<Value>> {
    let more: Vec<(Uuid, String, String)> = sqlx::query_as(concat!(
        "SELECT r.id, to_char(",
        on!(),
        ", 'YYYY-MM-DD'), c.name FROM billing.payment r JOIN platform.club c ON c.id = r.club_id WHERE r.id = ANY($1)"
    ))
    .bind(ids)
    .fetch_all(&mut *db)
    .await?;
    let more: HashMap<Uuid, (String, String)> = more.into_iter().map(|(id, on, club)| (id, (on, club))).collect();
    let rows = listed(db, caller, ids).await?.into_iter().map(|p| {
        let (on, club) = more.get(&p.id).cloned().unwrap_or_default();
        let how = match p.how.as_str() {
            "card" => "Card",
            "bank" => "Bank account",
            "cash" => "Cash",
            "check" => "Check",
            _ => "Wire",
        };
        let how = p.label.clone().unwrap_or_else(|| how.into());
        let payer = p.payer.clone().unwrap_or_else(|| "Unknown".into());
        let reference = p.reference.clone().or_else(|| p.provider_ref.clone());
        let amount = p.taken_minor.unwrap_or(p.amount_minor);
        let mut row = serde_json::to_value(p)?;
        for (field, value) in [("on", on), ("club", club), ("how", how), ("payer", payer)] {
            row[field] = value.into();
        }
        row["reference"] = reference.into();
        row["amount_minor"] = amount.into();
        Ok(row)
    });
    rows.collect()
}

/// A page of the payments, the newest first. Search takes a sum, a day, the last four digits of a card, the number of an invoice or of a payout, a reference and a name.
#[utoipa::path(get, path = "/v1/payments/page", operation_id = "pagePayments", tag = "Billing", params(Ask),
    responses((status = 200, body = ListedPayments), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListedPayments>> {
    let (ids, place) = asked(&app, &caller, &ask).await?.page(&app.pool).await?;
    let rows = listed(&mut *app.pool.acquire().await?, &caller, &ids).await?;
    Ok(Json(ListedPayments { rows, place }))
}

/// Places spread over the list of payments, for moving through it quickly.
#[utoipa::path(get, path = "/v1/payments/marks", operation_id = "markPayments", tag = "Billing", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(asked(&app, &caller, &ask).await?.marks(&app.pool).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(m: &Means) -> &'static str {
        match m {
            Means::Amount(_) => "amount",
            Means::Day(_) => "day",
            Means::LastFour(_) => "last_four",
            Means::Invoice(..) => "invoice",
            Means::Reference(_) => "reference",
            Means::Name(_) => "name",
        }
    }

    fn told(text: &str) -> Vec<(String, Vec<&'static str>)> {
        let today = NaiveDate::from_ymd_opt(2030, 3, 10).unwrap();
        understand(text, today).into_iter().map(|(w, m)| (w, m.iter().map(name).collect())).collect()
    }

    #[test]
    fn words_are_taken_for_all_they_can_be() {
        assert_eq!(told("129.00"), [("129.00".into(), vec!["amount", "reference"])]);
        assert_eq!(told("4242"), [("4242".into(), vec!["amount", "last_four", "invoice", "reference"])]);
        assert_eq!(told("INV-00012"), [("INV-00012".into(), vec!["invoice", "reference"])]);
        assert_eq!(told("ada"), [("ada".into(), vec!["name"])]);
        assert_eq!(told("$1,290.00")[0].1[0], "amount");
        assert_eq!(told("pi_3Ab9"), [("pi_3Ab9".into(), vec!["reference"])]);
    }

    #[test]
    fn a_day_without_a_year_is_the_last_one_there_was() {
        let today = NaiveDate::from_ymd_opt(2030, 3, 10).unwrap();
        let on = |text: &str| day(&text.split(' ').collect::<Vec<_>>(), today).map(|(d, n)| (d.to_string(), n));
        assert_eq!(on("4 nov 3270"), Some(("2029-11-04".into(), 2)));
        assert_eq!(on("March 9"), Some(("2030-03-09".into(), 2)));
        assert_eq!(on("4 Nov 2027"), Some(("2027-11-04".into(), 3)));
        assert_eq!(on("2030-01-31"), Some(("2030-01-31".into(), 1)));
        assert_eq!(on("4 novice"), None);
        assert_eq!(on("29 feb"), None);
    }

    #[test]
    fn a_word_that_is_nothing_finds_nothing() {
        assert_eq!(understand("!!", NaiveDate::MIN), [("!!".into(), vec![])]);
        let mut sql = QueryBuilder::new("");
        word(vec![], None)(&mut sql);
        assert_eq!(sql.into_string(), "false");
    }

    #[test]
    fn a_payment_taken_back_says_why_when_the_bank_did() {
        use super::super::payments::why_back;
        for (how, code, says) in [
            ("card", "unrecognized", Some("Payer did not recognize it")),
            ("card", "10.4", Some("Reported as fraud")),
            ("card", "disputed", None),
            ("bank", "R02", Some("Account closed")),
            ("bank", "R01", Some("Not enough money")),
            ("bank", "R10", Some("Payer did not agree")),
            ("bank", "R31", None),
        ] {
            assert_eq!(why_back(how, code), says, "{how} {code}");
        }
    }
}
