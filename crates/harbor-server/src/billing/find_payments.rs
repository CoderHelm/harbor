//! Payments, newest first, found by whatever somebody has in hand: a sum, a day, the last four digits of a card, the number
//! of an invoice, a number of the provider or of a payout, a name. Several words narrow it down.

use axum::Json;
use axum::extract::{Query, State};
use chrono::{DateTime, Datelike, Months, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, QueryBuilder};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::money::read_only;
use super::payments::{PaymentRow, rows};
use crate::app::App;
use crate::auth::Caller;
use crate::error::{Error, Problem, Result};
use crate::people::like;

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PaymentSearch {
    /// `club:<id>`. Left out it is every club you may see.
    pub scope: Option<String>,
    /// One to six words, such as `129.00 4 nov 3270`.
    pub search: Option<String>,
    /// `paid`, `declined`, or `open` for ones without an answer.
    pub state: Option<String>,
    /// `card`, `bank`, `cash`, `check` or `wire`.
    pub way: Option<String>,
    /// What `next` said.
    pub after: Option<String>,
    /// 50 when left out, 200 at most.
    pub limit: Option<i64>,
}

/// One word of a search, and everything it was taken for.
#[derive(Serialize, ToSchema, Debug, PartialEq, Eq)]
pub struct Understood {
    pub word: String,
    /// `amount`, `day`, `last_four`, `invoice`, `reference` or `name`. The payments shown fit one of them.
    pub taken_for: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct PaymentsFound {
    pub rows: Vec<PaymentRow>,
    pub next: Option<String>,
    /// How many there are. It stops counting at 10,000, and then `at_least` is true.
    pub total: i64,
    pub at_least: bool,
    pub understood: Vec<Understood>,
}

const COUNTED: i64 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Means {
    Amount(i64),
    Day(NaiveDate),
    LastFour(String),
    Invoice(String, i64),
    Reference(String),
    Name(String),
}

impl Means {
    fn text(&self) -> &'static str {
        match self {
            Means::Amount(_) => "amount",
            Means::Day(_) => "day",
            Means::LastFour(_) => "last_four",
            Means::Invoice(..) => "invoice",
            Means::Reference(_) => "reference",
            Means::Name(_) => "name",
        }
    }

    /// How few payments it leaves, so that the search begins with the fewest.
    fn few(&self) -> u8 {
        match self {
            Means::Reference(_) => 0,
            Means::Invoice(..) => 1,
            Means::LastFour(_) => 2,
            Means::Name(_) => 3,
            Means::Amount(_) => 4,
            Means::Day(_) => 5,
        }
    }

    pub(super) fn push(&self, sql: &mut QueryBuilder<Postgres>, clubs: &[Uuid]) {
        match self {
            Means::Amount(minor) => {
                sql.push("coalesce(p.taken_minor, p.amount_minor) = ").push_bind(*minor);
            }
            Means::Day(day) => {
                sql.push("(p.created_at >= ").push_bind(*day).push("::date - interval '1 day' AND p.created_at < ").push_bind(*day);
                sql.push("::date + interval '2 days' AND (p.created_at AT TIME ZONE (SELECT time_zone FROM platform.club WHERE id = p.club_id))::date = ")
                    .push_bind(*day)
                    .push(")");
            }
            Means::LastFour(digits) => {
                let cards = "FROM billing.payment_method WHERE right(label, 4) = ";
                sql.push(format!("(p.account_id = ANY(ARRAY(SELECT account_id {cards}")).push_bind(digits.clone());
                sql.push(format!(")) AND p.method_id = ANY(ARRAY(SELECT id {cards}")).push_bind(digits.clone()).push(")))");
            }
            Means::Invoice(prefix, number) => {
                let these = |sql: &mut QueryBuilder<Postgres>, what: &str| {
                    sql.push(format!("ARRAY(SELECT {what} FROM billing.invoice WHERE kind = 'invoice' AND club_id = ANY(")).push_bind(clubs.to_vec());
                    sql.push(") AND number = ").push_bind(*number).push(" AND (lower(prefix) = ").push_bind(prefix.clone());
                    sql.push(" OR ").push_bind(prefix.clone()).push(" = ''))");
                };
                sql.push("(p.account_id = ANY(");
                these(sql, "account_id");
                sql.push(") AND (p.invoice_id = ANY(");
                these(sql, "id");
                sql.push(") OR p.id = ANY(ARRAY(SELECT source_id FROM billing.settlement WHERE invoice_id = ANY(");
                these(sql, "id");
                sql.push(")))))");
            }
            Means::Reference(text) => {
                sql.push("p.id = ANY(ARRAY(SELECT id FROM billing.payment WHERE provider = ANY(ARRAY(SELECT DISTINCT provider FROM billing.provider_account)) AND provider_ref = ")
                    .push_bind(text.clone());
                sql.push(" UNION SELECT id FROM billing.payment WHERE reference IS NOT NULL AND lower(reference) = ").push_bind(text.to_lowercase());
                sql.push(" UNION SELECT payment_id FROM billing.refund WHERE provider_ref = ").push_bind(text.clone());
                sql.push(" UNION SELECT payment_id FROM billing.dispute WHERE provider_ref = ").push_bind(text.clone());
                sql.push(" UNION SELECT coalesce(l.payment_id, r.payment_id) FROM billing.payout o JOIN billing.payout_line l ON l.payout_id = o.id LEFT JOIN billing.refund r ON r.id = l.refund_id WHERE o.provider_ref = ")
                    .push_bind(text.clone());
                sql.push("))");
            }
            Means::Name(text) => {
                sql.push("p.account_id = ANY(ARRAY(SELECT a.id FROM people.person n JOIN billing.account a ON a.person_id = n.id WHERE lower(n.first_name || ' ' || n.last_name || ' ' || coalesce(n.preferred_name, '')) LIKE ")
                    .push_bind(like(text));
                sql.push(" UNION SELECT a.id FROM people.company n JOIN billing.account a ON a.company_id = n.id WHERE lower(n.name) LIKE ")
                    .push_bind(like(text))
                    .push("))");
            }
        }
    }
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

pub(super) fn meanings(word: &str) -> Vec<Means> {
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

/// What was typed, word by word. None when one of the words cannot be anything a payment has.
fn understand(text: &str, today: NaiveDate) -> Option<Vec<(String, Vec<Means>)>> {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < words.len() {
        if let Some((day, n)) = day(&words[at..], today) {
            out.push((words[at..at + n].join(" "), vec![Means::Day(day)]));
            at += n;
            continue;
        }
        let means = meanings(words[at]);
        if means.is_empty() {
            return None;
        }
        out.push((words[at].to_string(), means));
        at += 1;
    }
    Some(out)
}

struct Wanted {
    clubs: Vec<Uuid>,
    words: Vec<(String, Vec<Means>)>,
    states: Option<Vec<&'static str>>,
    way: Option<String>,
}

impl Wanted {
    /// Its payments, newest first. Each thing the first word can mean is a search of its own, so that every one of them has an index.
    fn sql(&self, what: &str, after: Option<(DateTime<Utc>, Uuid)>, limit: i64) -> QueryBuilder<Postgres> {
        let all: [Option<&Means>; 1] = [None];
        let first: Vec<Option<&Means>> = self.words.first().map_or(all.to_vec(), |w| w.1.iter().map(Some).collect());
        let mut sql = QueryBuilder::new(format!("SELECT {what} FROM ("));
        for (n, means) in first.iter().enumerate() {
            sql.push(if n > 0 { " UNION (" } else { "(" })
                .push("SELECT p.id, p.created_at FROM billing.payment p WHERE p.club_id = ANY(")
                .push_bind(self.clubs.clone())
                .push(")");
            if let Some(means) = means {
                sql.push(" AND ");
                means.push(&mut sql, &self.clubs);
            }
            for (_, others) in self.words.iter().skip(1) {
                for (i, other) in others.iter().enumerate() {
                    sql.push(if i > 0 { " OR " } else { " AND (" });
                    other.push(&mut sql, &self.clubs);
                }
                sql.push(")");
            }
            if let Some(states) = &self.states {
                sql.push(" AND p.state = ANY(").push_bind(states.clone()).push(")");
            }
            if let Some(way) = &self.way {
                sql.push(" AND p.how = ").push_bind(way.clone());
            }
            if let Some((at, id)) = after {
                sql.push(" AND (p.created_at, p.id) < (").push_bind(at).push(", ").push_bind(id).push(")");
            }
            sql.push(" ORDER BY p.created_at DESC, p.id DESC LIMIT ").push_bind(limit).push(")");
        }
        sql.push(") x");
        sql
    }
}

/// Find payments by whatever you have in hand, newest first.
#[utoipa::path(get, path = "/v1/payments/page", operation_id = "searchPayments", tag = "Billing", params(PaymentSearch), responses((status = 200, body = PaymentsFound), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, Query(q): Query<PaymentSearch>) -> Result<Json<PaymentsFound>> {
    let may = caller.clubs("billing.read")?;
    let unknown = || Error::invalid("scope", "Choose one of your clubs.");
    let one = match q.scope.as_deref() {
        None => None,
        Some(s) => {
            Some(s.strip_prefix("club:").and_then(|id| id.parse::<Uuid>().ok()).filter(|c| may.as_ref().is_none_or(|m| m.contains(c))).ok_or_else(unknown)?)
        }
    };
    let states = match q.state.as_deref() {
        None => None,
        Some("paid") => Some(vec!["paid"]),
        Some("declined") => Some(vec!["declined", "missed"]),
        Some("open") => Some(vec!["sent", "unknown", "pending"]),
        Some(_) => return Err(Error::invalid("state", "Choose paid, declined or open.")),
    };
    if q.way.as_deref().is_some_and(|w| !["card", "bank", "cash", "check", "wire"].contains(&w)) {
        return Err(Error::invalid("way", "Choose card, bank, cash, check or wire."));
    }
    let after: Option<(DateTime<Utc>, Uuid)> = match &q.after {
        None => None,
        Some(a) => Some(
            a.split_once('_')
                .and_then(|(at, id)| Some((DateTime::parse_from_rfc3339(at).ok()?.to_utc(), id.parse().ok()?)))
                .ok_or_else(|| Error::invalid("after", "Load the list again."))?,
        ),
    };
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut tx = read_only(&app).await?;
    let clubs: Vec<(Uuid, NaiveDate)> =
        sqlx::query_as("SELECT id, platform.today(id) FROM platform.club WHERE ($1::uuid[] IS NULL OR id = ANY($1)) AND ($2::uuid IS NULL OR id = $2)")
            .bind(&may)
            .bind(one)
            .fetch_all(&mut *tx)
            .await?;
    if one.is_some() && clubs.is_empty() {
        return Err(unknown());
    }
    let today = clubs.iter().map(|c| c.1).max().unwrap_or(NaiveDate::MIN);
    let text = q.search.as_deref().unwrap_or_default();
    if text.split_whitespace().count() > 6 || text.chars().count() > 200 {
        return Err(Error::invalid("search", "Use at most six words."));
    }
    let words = understand(text, today).ok_or_else(|| Error::invalid("search", "Use a sum, a day, four digits, a number or a name."))?;
    let understood = words.iter().map(|(word, means)| Understood { word: word.clone(), taken_for: means.iter().map(|m| m.text().into()).collect() }).collect();
    let mut wanted = Wanted { clubs: clubs.into_iter().map(|c| c.0).collect(), words, states, way: q.way.clone() };
    wanted.words.sort_by_key(|w| w.1.iter().map(Means::few).max());

    let counted: i64 = wanted.sql("count(*)", None, COUNTED + 1).build_query_scalar().fetch_one(&mut *tx).await?;
    let mut ids: Vec<(Uuid, DateTime<Utc>)> = wanted
        .sql("id, created_at", after, limit + 1)
        .push(" ORDER BY created_at DESC, id DESC LIMIT ")
        .push_bind(limit + 1)
        .build_query_as()
        .fetch_all(&mut *tx)
        .await?;
    let more = ids.len() as i64 > limit;
    ids.truncate(limit as usize);
    let next = ids.last().filter(|_| more).map(|(id, at)| format!("{}_{id}", at.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)));
    let these: Vec<Uuid> = ids.iter().map(|i| i.0).collect();
    let found: Vec<PaymentRow> = sqlx::query_as(crate::db::fixed(format!("{} WHERE p.id = ANY($1) ORDER BY p.created_at DESC, p.id DESC", rows())))
        .bind(&these)
        .fetch_all(&mut *tx)
        .await?;
    let now = Utc::now();
    let rows = found.into_iter().map(|p| p.told_at(now)).collect();
    Ok(Json(PaymentsFound { rows, next, total: counted.min(COUNTED), at_least: counted > COUNTED, understood }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(text: &str) -> Vec<(String, Vec<&'static str>)> {
        let today = NaiveDate::from_ymd_opt(2030, 3, 10).unwrap();
        understand(text, today).unwrap().into_iter().map(|(w, m)| (w, m.iter().map(Means::text).collect())).collect()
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
    fn a_word_that_is_nothing_is_refused() {
        assert!(understand("!!", NaiveDate::MIN).is_none());
    }
}
