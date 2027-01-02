//! Finding members among a million, and those of them who owe: the lists and the picker.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Query, State};
use chrono::NaiveDate;
use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::db::fixed;
use crate::error::{Problem, Result};
use crate::list_kinds::covers;
use crate::lists::{self, Adds, Ask, Asked, Choice, ChoiceList, Field, Holds, List, ListMarks, ListPlace, Seek};

const STATUSES: &[&str] = &["active", "leaving", "frozen", "starts", "ended", "none"];
const WHY: &[&str] = &["no_method", "closed", "expired", "funds", "declined", "invoice"];

/// Whether these clubs look after somebody, as `people.at_clubs` says it, asked of `people.listed r`.
macro_rules! looked_after_by {
    ($clubs:literal) => {
        concat!(
            "(r.clubs && ",
            $clubs,
            " OR (r.plan_ids && ARRAY(SELECT plan_id FROM catalog.plan_reach WHERE cardinality(clubs) = 0 OR clubs && ",
            $clubs,
            ") AND (NOT r.leaves_one OR people.at_clubs(r.id, ",
            $clubs,
            "))))"
        )
    };
}
pub(crate) use looked_after_by;
const MINE: &str = looked_after_by!("{}");
/// The same without an index on the clubs. Nearly everybody is at home at one of them, which is seen at once.
macro_rules! at_many {
    () => {
        "(r.home_club_id = ANY({})) IS TRUE OR (r.clubs && {}) IS TRUE"
    };
}
const MINE_OF_MANY: &str = concat!(
    at_many!(),
    " OR (r.plan_ids && ARRAY(SELECT plan_id FROM catalog.plan_reach WHERE cardinality(clubs) = 0 OR clubs && {})
  AND (NOT r.leaves_one OR people.at_clubs(r.id, {}))) IS TRUE"
);
const SEARCH: &str = "r.words LIKE {}";
const SHORT: &str = "r.last_name LIKE {} OR r.first_name LIKE {}";

const NAME: Field = Field::new("name", Holds::Text).sort(&["r.last_name", "r.first_name"]);
const NUMBER: Field = Field::new("number", Holds::Text).empty("r.number = ''").sort(&["r.number"]);
const PLAN: Field = Field::new("plan_id", Holds::Id).is("r.plan_ids && {}");
const CLUB: Field = Field::new("club_id", Holds::Id).is("r.home_club_id = ANY({})");
const REGION: Field = Field::new("region_id", Holds::Region).is("r.home_club_id = ANY({})");
const COMPANY: Field = Field::new("company_id", Holds::Id).is("r.company_ids && {}").empty("cardinality(r.company_ids) = 0");
const JOINED: Field =
    Field::new("joined", Holds::Day).is("r.joined_on").some("r.joined_on > '-infinity'").empty("r.joined_on = '-infinity'").sort(&["r.joined_on"]);
const AGE: Field = Field::new("age", Holds::Age).is("r.born_on").some("r.born_on < 'infinity'").empty("r.born_on = 'infinity'").sort(&["r.born_on"]);
const STATUS: Field = Field::new("status", Holds::OneOf(STATUSES))
    .is("(r.state = ANY({}) AND NOT (r.state = 'active' AND coalesce(r.ends_on <= {today} + 30, false)))
      OR ('leaving' = ANY({}) AND r.state = 'active' AND r.ends_on <= {today} + 30)");
const WAY: Field = Field::new("way_to_pay", Holds::OneOf(&["card", "bank", "invoice", "none"])).is("r.way_to_pay = ANY({})");
/// Harbor bills nothing yet to somebody whose last payment in the previous system is still open.
const BILLING: Field = Field::new("billing", Holds::OneOf(&["waits"]))
    .is("'waits' = ANY({}) AND r.id IN (SELECT a.person_id FROM platform.last_charge_now l JOIN billing.account a ON a.id = l.account_id
      WHERE l.open AND ({at}::uuid[] IS NULL OR a.club_id = ANY({at})))");
/// A child nobody may sign for. Without a birth date `people.adult_now` says who is one, and that is worked out once, not for each person.
macro_rules! no_guardian {
    ($today:literal) => {
        concat!(
            "(r.signed_until < ",
            $today,
            " AND (r.born_on < 'infinity' AND r.born_on > ",
            $today,
            " - interval '18 years' OR r.born_on = 'infinity' AND r.id = ANY (ARRAY(
               SELECT p.id FROM people.person p JOIN people.adult_now a ON a.person_id = p.id WHERE p.birth_date IS NULL AND NOT a.adult))))"
        )
    };
}
/// Somebody frozen until nobody knows when. It is worked out once, not for each person.
macro_rules! no_end {
    () => {
        "r.id = ANY (ARRAY(SELECT person_id FROM memberships.endless_freeze))"
    };
}
/// One person of each membership that Harbor could not bring up to date. It is worked out once, not for each person.
macro_rules! late {
    () => {
        "r.id = ANY (ARRAY(SELECT coalesce((SELECT o.person_id FROM memberships.membership_person o WHERE o.membership_id = m.id
             ORDER BY o.role = 'holder' DESC, o.starts_on DESC, o.id LIMIT 1), a.person_id)
           FROM platform.job_try t JOIN memberships.membership m ON m.id = t.job_id JOIN billing.account a ON a.id = m.account_id WHERE t.kind = 'membership' AND m.state <> 'ended'
             AND (m.next_on IS NULL OR m.next_on <= platform.today(m.club_id))))"
    };
}
/// As `/v1/people` asks for them.
pub(crate) const LATE: &str = late!();
pub(crate) const NO_WAY: &str = "r.lacks_way";
pub(crate) const NO_END: &str = no_end!();
pub(crate) const NO_GUARDIAN: &str = no_guardian!("(SELECT platform.today(NULL))");

/// Leaves only those of `people.listed r` whom these clubs look after.
pub(crate) fn looked_after(q: &mut QueryBuilder<Postgres>, clubs: &[Uuid]) {
    q.push("(");
    for (n, part) in (if clubs.len() > lists::MANY { MINE_OF_MANY } else { MINE }).split("{}").enumerate() {
        if n > 0 {
            q.push_bind(clubs.to_vec());
        }
        q.push(part);
    }
    q.push(")");
}

const NEEDS: Field = Field::new("needs", Holds::OneOf(&["guardian", "way_to_pay", "nobody_covered", "no_end", "up_to_date"]))
    .is(concat!(
        "('guardian' = ANY({}) AND ",
        no_guardian!("{today}"),
        ") OR ('way_to_pay' = ANY({}) AND r.lacks_way) OR ('nobody_covered' = ANY({}) AND r.pays_for_nobody) OR ('no_end' = ANY({}) AND ",
        no_end!(),
        ") OR ('up_to_date' = ANY({}) AND ",
        late!(),
        ")"
    ))
    .empty(concat!("NOT ", no_guardian!("{today}"), " AND NOT r.lacks_way AND NOT r.pays_for_nobody AND NOT ", no_end!(), " AND NOT ", late!()))
    .some(concat!("r.lacks_way OR r.pays_for_nobody OR ", no_guardian!("{today}"), " OR ", no_end!(), " OR ", late!()));

pub(crate) static PEOPLE: List = List {
    name: "people",
    from: "people.listed r {sample}",
    mine: MINE,
    at: "r.clubs && {}",
    many: Some((MINE_OF_MANY, at_many!())),
    search: SEARCH,
    short: SHORT,
    fields: &[
        NAME,
        NUMBER,
        STATUS,
        PLAN,
        CLUB,
        REGION,
        COMPANY,
        // What they owe in one currency. For whoever owes in several it is the one most clubs use.
        Field::new("owes", Holds::Money)
            .join(
                "LEFT JOIN (SELECT DISTINCT ON (person_id) person_id, currency, sum(open_minor)::bigint AS owes FROM billing.owing
                     WHERE open_minor > 0 AND ({currency}::text IS NULL OR currency = {currency}) AND ({at}::uuid[] IS NULL OR club_id = ANY({at})) GROUP BY person_id, currency
                   ORDER BY person_id, array_position({currencies}::text[], currency::text) DESC NULLS LAST) o ON o.person_id = r.id",
            )
            .is("coalesce(o.owes, 0)")
            .empty("o.owes IS NULL")
            .of("o.currency")
            .sort(&["coalesce(o.owes, 0)"])
            .some("o.owes > 0")
            .ahead("o.owes > 0 AND r.id = ANY(ARRAY(SELECT person_id FROM billing.owing WHERE open_minor > 0 AND ({at}::uuid[] IS NULL OR club_id = ANY({at}))))"),
        JOINED,
        AGE,
        WAY,
        BILLING,
        NEEDS,
    ],
    usual: "name",
    sums: &[],
};

/// What may be missing, without a way to pay.
const NEEDS_BUT_A_WAY: Field = Field::new("needs", Holds::OneOf(&["guardian", "nobody_covered", "no_end", "up_to_date"]))
    .is(concat!(
        "('guardian' = ANY({}) AND ",
        no_guardian!("{today}"),
        ") OR ('nobody_covered' = ANY({}) AND r.pays_for_nobody) OR ('no_end' = ANY({}) AND ",
        no_end!(),
        ") OR ('up_to_date' = ANY({}) AND ",
        late!(),
        ")"
    ))
    .empty(concat!("NOT ", no_guardian!("{today}"), " AND NOT r.pays_for_nobody AND NOT ", no_end!(), " AND NOT ", late!()))
    .some(concat!("r.pays_for_nobody OR ", no_guardian!("{today}"), " OR ", no_end!(), " OR ", late!()));

/// For whoever may not read the bills of all the clubs they ask for.
pub(crate) static WITHOUT_MONEY: List = List { fields: &[NAME, NUMBER, STATUS, PLAN, CLUB, COMPANY, JOINED, AGE, NEEDS_BUT_A_WAY], ..PEOPLE };

/// Somebody who is at home at one of the clubs, or a company that owes one of them.
const FROM_THERE: &str = "r.home_club_id = ANY({}) OR (r.kind = 'company' AND EXISTS (SELECT 1 FROM billing.owing w WHERE w.company_id = r.id AND w.open_minor > 0 AND w.club_id = ANY({})))";

/// Why each account is not paid. For people it is kept, for companies it is worked out when somebody asks, as there are few.
macro_rules! why_unpaid {
    ("person_id") => {
        "billing.unpaid"
    };
    ("company_id") => {
        "(SELECT account_id, late_since, why, tries, told_on FROM billing.to_unpaid WHERE person_id IS NULL)"
    };
}

/// What each payer owes at the clubs that are looked at, one row each. For whoever owes in several currencies it is the one most clubs use:
/// its place among them stands before the amount, so that the largest number is the one, and nothing has to be sorted.
macro_rules! owed {
    ($payer:tt) => {
        concat!(
            "(SELECT payer, max(owes) % 1000000000000000 AS owes, coalesce(({currencies}::text[])[max(owes) / 1000000000000000], min(currency::text)) AS currency, greatest(0, {today} - min(late_since))::bigint AS late_days, min(why) AS why, coalesce(sum(tries), 0)::bigint AS tries,
               max(told_on) AS told_on, min(club) AS club FROM (
             SELECT w.",
            $payer,
            " AS payer, w.currency, coalesce(array_position({currencies}::text[], w.currency::text), 0) * 1000000000000000 + sum(w.open_minor)::bigint AS owes, min(u.late_since) AS late_since, sum(u.tries) AS tries, max(u.told_on) AS told_on, min(lower(c.name)) AS club,
               min(billing.why_unpaid(u.why, w.method_until, {today})) AS why
             FROM billing.owing w JOIN platform.club c ON c.id = w.club_id LEFT JOIN ",
            why_unpaid!($payer),
            " u ON u.account_id = w.account_id
             WHERE w.open_minor > 0 AND w.",
            $payer,
            " IS NOT NULL AND ({currency}::text IS NULL OR w.currency = {currency}) AND ({at}::uuid[] IS NULL OR w.club_id = ANY({at}))
             GROUP BY 1, w.currency) x GROUP BY payer) d"
        )
    };
}

/// One row for each person and each company that owes, with all they owe at the clubs that are looked at.
/// A company stands under its name, and has nothing of what only a person has.
pub(crate) static UNPAID: List = List {
    name: "unpaid",
    from: concat!(
        "(SELECT 'person'::text AS kind, d.payer AS id, l.last_name, l.first_name, l.words, l.number, l.home_club_id, l.state, l.ends_on, l.plan_ids, l.company_ids, l.way_to_pay, l.lacks_way, l.pays_for_nobody, l.signed_until, l.joined_on, l.born_on,
            d.owes, d.currency, d.late_days, d.why, d.tries, d.told_on, d.club
          FROM ",
        owed!("person_id"),
        " LEFT JOIN people.listed l ON l.id = d.payer
          UNION ALL SELECT 'company'::text, d.payer, lower(f.name), ''::text, lower(concat_ws(' ', f.name, f.contact_name, f.contact_email)), ''::text, NULL::uuid, 'company'::text, NULL::date, ARRAY[]::uuid[], ARRAY[d.payer], NULL::text, false, false, 'infinity'::date, '-infinity'::date, 'infinity'::date,
            d.owes, d.currency, d.late_days, d.why, d.tries, d.told_on, d.club
          FROM ",
        owed!("company_id"),
        " LEFT JOIN people.company f ON f.id = d.payer) r"
    ),
    // The clubs are asked where the money is owed.
    mine: "true",
    at: "true",
    many: None,
    search: SEARCH,
    short: SHORT,
    fields: &[
        Field::new("kind", Holds::OneOf(&["person", "company"])).is("r.kind = ANY({})"),
        NAME,
        NUMBER,
        STATUS,
        PLAN,
        Field::new("club_id", Holds::Id).is(FROM_THERE),
        Field::new("region_id", Holds::Region).is(FROM_THERE),
        COMPANY,
        Field::new("owes", Holds::Money).is("r.owes").empty("false").of("r.currency").sort(&["r.owes"]),
        Field::new("late_days", Holds::Number).is("coalesce(r.late_days, 0)").sort(&["coalesce(r.late_days, 0)"]),
        Field::new("why", Holds::OneOf(WHY)).is("r.why = ANY({})").empty("r.why IS NULL").sort(&["coalesce(r.why, '')"]),
        Field::new("tries", Holds::Number).is("r.tries").sort(&["r.tries"]),
        Field::new("told_on", Holds::Day).is("r.told_on").empty("r.told_on IS NULL").sort(&["coalesce(r.told_on, '-infinity')"]),
        Field::new("club", Holds::Text).sort(&["r.club"]),
        JOINED,
        AGE,
        WAY,
        NEEDS,
    ],
    usual: "-owes",
    sums: &[Adds {
        name: "owes_minor",
        when: |_| true,
        sql: "SELECT currency::text, sum(open_minor)::bigint FROM billing.owing WHERE open_minor > 0 AND ({currency}::text IS NULL OR currency = {currency})
           AND ({at}::uuid[] IS NULL OR club_id = ANY({at})) AND coalesce(person_id, company_id) IN (SELECT r.id{from}) GROUP BY currency",
    }],
};

#[derive(Serialize, FromRow, ToSchema)]
pub struct MemberRow {
    pub id: Uuid,
    pub name: String,
    /// Their number in the system they were brought over from.
    pub number: Option<String>,
    /// `active`, `leaving` when the membership ends in the next 30 days, `frozen`, `starts` when it has not begun, `ended`, or `none`.
    pub status: String,
    /// The plan of the membership that says most about them.
    pub plan: Option<String>,
    pub club: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    /// What they owe in `currency`, at those of the clubs you asked for whose bills you may read, and null when there are none.
    /// For somebody who owes in several currencies this is the one in the currency most clubs use.
    pub owes_minor: Option<i64>,
    pub currency: Option<String>,
    pub joined: Option<NaiveDate>,
    pub age: Option<i32>,
    /// What is missing: `guardian` for a child nobody signs for, `way_to_pay`, `nobody_covered` for somebody who pays for a membership
    /// nobody is on, `no_end` for a freeze without a last day, or `up_to_date` for a membership Harbor could not update. Only the first of these that holds. A way to pay is only named
    /// to whoever may read the bills of all the clubs you asked for.
    pub needs: Option<String>,
    pub company: Option<String>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct UnpaidRow {
    /// `person`, or `company`. A company has its name, the first of the clubs it owes, the email of its contact and what is said about the debt. Its `status` is `none`.
    pub kind: String,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub person: MemberRow,
    /// How long the oldest part has been due. 0 when nothing is due yet.
    pub late_days: i64,
    /// `no_method` when there is no usual way to pay, `closed`, `expired`, `funds` when there was not enough money, `declined` for any
    /// other refusal, or `invoice` for somebody who is sent invoices. Null when nothing went wrong yet.
    pub why: Option<String>,
    /// How often a card or bank account was tried for this debt.
    pub tries: i64,
    /// When they were last reminded of it.
    pub told_on: Option<NaiveDate>,
    /// The usual way to pay in words.
    pub card: Option<String>,
    pub invoices: i64,
}

#[derive(Serialize, ToSchema)]
pub struct MemberPage {
    pub rows: Vec<MemberRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

#[derive(Serialize, ToSchema)]
pub struct UnpaidPage {
    pub rows: Vec<UnpaidRow>,
    #[serde(flatten)]
    pub place: ListPlace,
}

/// The rows of a page. $1 is the ids, $2 the clubs whose bills are read, $3 the currency, $4 the day and $5 the currencies of the clubs, the one most clubs use last.
fn rows(ways: bool, more: &str, from: &str) -> String {
    let way = if ways { "WHEN r.lacks_way THEN 'way_to_pay' " } else { "" };
    let needs = format!(
        "CASE WHEN {} THEN 'guardian' {way}WHEN r.pays_for_nobody THEN 'nobody_covered'
          WHEN EXISTS (SELECT 1 FROM memberships.endless_freeze WHERE person_id = r.id AND membership_id = ANY (ARRAY(
            SELECT membership_id FROM memberships.membership_person WHERE person_id = r.id
            UNION SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id WHERE a.person_id = r.id))) THEN 'no_end'
          WHEN {LATE} THEN 'up_to_date' END",
        no_guardian!("$4")
    );
    format!(
        "SELECT r.id, p.first_name || ' ' || p.last_name AS name, (SELECT min(value) FROM people.person_external_ref WHERE person_id = r.id) AS number,
           CASE WHEN r.state = 'active' AND r.ends_on <= $4 + 30 THEN 'leaving' ELSE r.state END AS status, m.plan, c.name AS club,
           (SELECT value FROM people.person_contact WHERE person_id = r.id AND kind = 'phone' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS phone,
           (SELECT value FROM people.person_contact WHERE person_id = r.id AND kind = 'email' AND ended_at IS NULL ORDER BY is_primary DESC, id LIMIT 1) AS email,
           CASE WHEN cardinality($2::uuid[]) = 0 THEN NULL ELSE coalesce(o.owes, 0)::bigint END AS owes_minor, coalesce(o.currency, c.currency)::text AS currency, p.joined_on AS joined,
           date_part('year', age($4, p.birth_date))::int AS age, {needs} AS needs,
           (SELECT min(name) FROM people.company WHERE id = ANY(r.company_ids)) AS company{more}
         FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN people.listed r ON r.id = x.id JOIN people.person p ON p.id = r.id LEFT JOIN platform.club c ON c.id = r.home_club_id
         LEFT JOIN LATERAL (SELECT pl.name AS plan FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id JOIN catalog.plan pl ON pl.id = m.plan_id
           WHERE o.person_id = r.id ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id LIMIT 1) m ON true
         LEFT JOIN LATERAL (SELECT currency, sum(open_minor) AS owes FROM billing.owing WHERE person_id = r.id AND open_minor > 0 AND ($2::uuid[] IS NULL OR club_id = ANY($2))
           AND ($3::text IS NULL OR currency = $3) GROUP BY currency ORDER BY array_position($5::text[], currency::text) DESC NULLS LAST LIMIT 1) o ON true{from}
         ORDER BY x.n"
    )
}

/// The companies among the rows of a page of who owes, asked with the same five values as [`rows`].
const COMPANIES_UNPAID: &str =
    "SELECT 'company' AS kind, f.id, f.name, NULL::text AS number, 'none' AS status, NULL::text AS plan, d.club, NULL::text AS phone, f.contact_email AS email, d.owes AS owes_minor, d.currency,
       NULL::date AS joined, NULL::int AS age, NULL::text AS needs, NULL::text AS company, coalesce(greatest(0, $4 - d.late_since), 0)::bigint AS late_days, d.why, d.tries, d.told_on, d.card, d.invoices
     FROM people.company f CROSS JOIN LATERAL (
       SELECT (array_agg(o.owes ORDER BY o.place DESC NULLS LAST))[1] AS owes, (array_agg(o.currency ORDER BY o.place DESC NULLS LAST))[1] AS currency, min(o.club) AS club, min(o.late_since) AS late_since, min(o.why) AS why,
         sum(o.tries)::bigint AS tries, max(o.told_on) AS told_on, (array_agg(o.card) FILTER (WHERE o.card IS NOT NULL))[1] AS card, sum(o.invoices)::bigint AS invoices
       FROM (SELECT w.currency::text AS currency, array_position($5::text[], w.currency::text) AS place, sum(w.open_minor)::bigint AS owes, min(c.name) AS club, min(u.late_since) AS late_since,
             min(billing.why_unpaid(u.why, w.method_until, $4)) AS why, coalesce(sum(u.tries), 0) AS tries, max(u.told_on) AS told_on, min(y.label) AS card, coalesce(sum(u.invoices), 0) AS invoices
           FROM billing.owing w JOIN platform.club c ON c.id = w.club_id LEFT JOIN billing.to_unpaid u ON u.account_id = w.account_id LEFT JOIN billing.payment_method y ON y.account_id = w.account_id AND y.is_default
           WHERE w.company_id = f.id AND w.open_minor > 0 AND ($2::uuid[] IS NULL OR w.club_id = ANY($2)) AND ($3::text IS NULL OR w.currency = $3) GROUP BY w.currency) o
       HAVING count(*) > 0) d
     WHERE f.id = ANY($1)";

async fn read<T: for<'r> FromRow<'r, PgRow> + Send + Unpin>(
    db: &mut PgConnection,
    sql: String,
    asked: &Asked,
    bills: Option<Vec<Uuid>>,
    ids: &[Uuid],
) -> Result<Vec<T>> {
    Ok(sqlx::query_as(fixed(sql)).bind(ids).bind(bills).bind(asked.currency()).bind(asked.today()).bind(asked.currencies()).fetch_all(db).await?)
}

/// These rows of the list of members, in this order, with as much about money as the caller may know.
pub(crate) async fn member_rows(db: &mut PgConnection, caller: &Caller, asked: &Asked, ids: &[Uuid]) -> Result<Vec<MemberRow>> {
    let bills = covers(caller, "billing.read", asked.clubs().map(Vec::as_slice));
    let read_at = overlap(asked.clubs().cloned(), caller.clubs_or_none("billing.read"));
    read(db, rows(bills, "", ""), asked, read_at, ids).await
}

/// These rows of the list of who owes, in this order: people and companies.
pub(crate) async fn debt_rows(db: &mut PgConnection, asked: &Asked, ids: &[Uuid]) -> Result<Vec<UnpaidRow>> {
    let sql = rows(
        true,
        ", 'person' AS kind, coalesce(greatest(0, $4 - d.late_since), 0)::bigint AS late_days, d.why, d.tries, d.told_on, d.card, d.invoices",
        " CROSS JOIN LATERAL (SELECT min(u.late_since) AS late_since, coalesce(sum(u.tries), 0)::bigint AS tries, max(u.told_on) AS told_on, coalesce(sum(u.invoices), 0)::bigint AS invoices,
            min(billing.why_unpaid(u.why, w.method_until, $4)) AS why,
            (array_agg(y.label ORDER BY w.open_minor DESC, w.account_id) FILTER (WHERE y.label IS NOT NULL))[1] AS card
          FROM billing.owing w LEFT JOIN billing.unpaid u ON u.account_id = w.account_id LEFT JOIN billing.payment_method y ON y.account_id = w.account_id AND y.is_default
          WHERE w.person_id = r.id AND w.open_minor > 0 AND ($2::uuid[] IS NULL OR w.club_id = ANY($2)) AND ($3::text IS NULL OR w.currency = $3)) d",
    );
    let mut debts: Vec<UnpaidRow> = read(db, sql, asked, asked.clubs().cloned(), ids).await?;
    debts.extend(read::<UnpaidRow>(db, COMPANIES_UNPAID.into(), asked, asked.clubs().cloned(), ids).await?);
    let place_of: HashMap<Uuid, usize> = ids.iter().enumerate().map(|(n, id)| (*id, n)).collect();
    debts.sort_by_key(|r| place_of.get(&r.person.id).copied());
    Ok(debts)
}

/// Works out who could not be when they were changed.
pub async fn later(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let who: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM people.list_later WHERE person_id IN (SELECT person_id FROM people.list_later ORDER BY person_id LIMIT 5000) RETURNING person_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    if !who.is_empty() {
        sqlx::query("SELECT people.list_again($1), billing.unpaid_again($1)").bind(who).execute(&mut *tx).await?;
    }
    Ok(tx.commit().await?)
}

/// Whether a question is about what somebody owes or how they pay.
fn about_money(ask: &Ask) -> bool {
    let sorts = ask.sort.as_deref().is_some_and(|s| s.split(',').any(|name| name.trim().trim_start_matches('-') == "owes"));
    sorts
        || ask.filters.iter().any(|w| {
            let mut parts = w.splitn(3, ':');
            match parts.next() {
                Some("owes" | "way_to_pay" | "billing" | "currency") => true,
                Some("needs") => parts.nth(1).is_some_and(|v| v.contains("way_to_pay")),
                _ => false,
            }
        })
}

/// Reads a question about the members. A question about
/// money is only answered for the clubs whose bills they may read.
async fn members(app: &App, caller: &Caller, ask: &Ask) -> Result<Asked> {
    let mine = caller.clubs("people.read")?;
    let club = ask.scope.as_deref().and_then(|s| s.strip_prefix("club:")?.parse::<Uuid>().ok());
    let mut db = app.pool.acquire().await?;
    if about_money(ask) {
        if let Some(club) = club {
            caller.need_at("billing.read", club)?;
        }
        return PEOPLE.read(&mut db, ask, overlap(mine, caller.clubs("billing.read")?)).await;
    }
    let all = match (caller.clubs_or_none("billing.read"), club, &mine) {
        (None, _, _) => true,
        (Some(bills), Some(club), _) => bills.contains(&club),
        (Some(bills), None, Some(mine)) => mine.iter().all(|c| bills.contains(c)),
        (Some(_), None, None) => false,
    };
    if all { PEOPLE.read(&mut db, ask, mine).await } else { WITHOUT_MONEY.read(&mut db, ask, mine).await }
}

/// A page of the members. What they owe and whether they have a way to pay, and finding them by it, takes `billing.read`.
#[utoipa::path(get, path = "/v1/people/page", operation_id = "pagePeople", tag = "People", params(Ask),
    responses((status = 200, body = MemberPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<MemberPage>> {
    let asked = members(&app, &caller, &ask).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(MemberPage { rows: member_rows(&mut *app.pool.acquire().await?, &caller, &asked, &ids).await?, place }))
}

/// What needs somebody: what it is called, and what finds them in the list of members or, for who owes, in the list of who owes. Money comes first.
const ATTENTION: &[(&str, &List, &str)] = &[
    ("owes", &UNPAID, ""),
    ("no_payment_method", &PEOPLE, "needs:any:way_to_pay"),
    ("nobody_covered", &PEOPLE, "needs:any:nobody_covered"),
    ("no_guardian", &PEOPLE, "needs:any:guardian"),
    ("endless_freeze", &PEOPLE, "needs:any:no_end"),
    ("not_up_to_date", &PEOPLE, "needs:any:up_to_date"),
    ("not_billed_yet", &PEOPLE, "billing:any:waits"),
    ("ending_soon", &PEOPLE, "status:any:leaving"),
];

#[derive(Serialize, ToSchema)]
pub struct Attention {
    /// What they are called. `/v1/people` knows it as a `standing`.
    pub code: String,
    /// The list that shows them: `people` for `/v1/people/page`, `unpaid` for `/v1/unpaid/page`.
    pub list: String,
    /// Each `where` that finds them in that list. Without one, it is the whole list.
    pub filters: Vec<String>,
    /// One `where` for `/v1/people/page`, as a page of an earlier version reads it. Read `list` and `filters` instead.
    pub filter: String,
    /// How many the list finds.
    pub count: i64,
}

/// How many the list finds for each of them, at the clubs of `at` or at all the caller looks after. It is the question of the list itself, so a number and what is behind it are one count.
/// Who has no way to pay is counted at the club where they are at home, as in the list of clubs.
pub async fn attention(db: &mut PgConnection, caller: &Caller, at: Option<(String, Vec<Uuid>)>) -> Result<Vec<Attention>> {
    let mut q = QueryBuilder::new("");
    let mut asked = Vec::new();
    for (code, list, filter) in ATTENTION {
        let mut filters: Vec<String> = Some(*filter).filter(|f| !f.is_empty()).map(String::from).into_iter().collect();
        if let ("no_payment_method", Some((kind @ ("club" | "region"), id))) = (*code, at.as_ref().and_then(|(scope, _)| scope.split_once(':'))) {
            filters.push(format!("{kind}_id:any:{id}"));
        }
        let ask = Ask { scope: at.as_ref().map(|(scope, _)| scope.clone()), filters: filters.clone(), ..Ask::default() };
        // Whoever does not see the billing gets no number about money.
        let mine = match (list.name, caller.clubs("people.read"), caller.clubs("billing.read")) {
            ("unpaid", _, Ok(bills)) => bills,
            ("people", Ok(people), Ok(bills)) if about_money(&ask) => overlap(people, bills),
            ("people", Ok(people), _) if !about_money(&ask) => people,
            _ => continue,
        };
        if at.as_ref().is_none_or(|(_, clubs)| mine.as_ref().is_none_or(|m| clubs.iter().any(|c| m.contains(c)))) {
            q.push(if asked.is_empty() { "SELECT ARRAY[(" } else { "), (" });
            list.read(&mut *db, &ask, mine).await?.counts(&mut q);
            let filter = if list.name == "unpaid" { "owes:empty:no" } else { *filter };
            asked.push(Attention { code: code.to_string(), list: list.name.into(), filters, filter: filter.into(), count: 0 });
        }
    }
    if asked.is_empty() {
        return Ok(asked);
    }
    let counts: Vec<i64> = q.push(")]").build_query_scalar().persistent(false).fetch_one(db).await?;
    for (a, n) in asked.iter_mut().zip(counts) {
        a.count = n;
    }
    asked.retain(|a| a.count > 0);
    Ok(asked)
}

/// Places spread over the list of members, for moving through it quickly.
#[utoipa::path(get, path = "/v1/people/marks", operation_id = "markPeople", tag = "People", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    Ok(Json(members(&app, &caller, &ask).await?.marks(&app.pool).await?))
}

/// A page of the people and companies who owe, with why.
#[utoipa::path(get, path = "/v1/unpaid/page", operation_id = "pageUnpaid", tag = "Billing", params(Ask),
    responses((status = 200, body = UnpaidPage), (status = 422, body = Problem)))]
pub async fn unpaid(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<UnpaidPage>> {
    let asked = UNPAID.read(&mut *app.pool.acquire().await?, &ask, caller.clubs("billing.read")?).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    Ok(Json(UnpaidPage { rows: debt_rows(&mut *app.pool.acquire().await?, &asked, &ids).await?, place }))
}

/// Places spread over the list of who owes, for moving through it quickly.
#[utoipa::path(get, path = "/v1/unpaid/marks", operation_id = "markUnpaid", tag = "Billing", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn unpaid_marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let asked = UNPAID.read(&mut *app.pool.acquire().await?, &ask, caller.clubs("billing.read")?).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

/// Find a member to choose.
#[utoipa::path(get, path = "/v1/find/people", operation_id = "findPerson", tag = "People", params(Seek),
    responses((status = 200, body = ChoiceList), (status = 422, body = Problem)))]
pub async fn find(State(app): State<App>, caller: Caller, Query(q): Query<Seek>) -> Result<Json<ChoiceList>> {
    let asked = PEOPLE.read(&mut *app.pool.acquire().await?, &q.ask()?, caller.clubs("people.read")?).await?;
    let rows: Vec<Choice> = sqlx::query_as(
        "SELECT r.id, p.first_name || ' ' || p.last_name AS name, (SELECT min(value) FROM people.person_external_ref WHERE person_id = r.id) AS number,
           nullif(concat_ws(', ', c.name, m.plan), '') AS detail, nullif(r.state, 'active') AS state, NULL::text AS problem, NULL::text AS \"group\", true AS can, false AS asks_reason
         FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n) JOIN people.listed r ON r.id = x.id JOIN people.person p ON p.id = r.id LEFT JOIN platform.club c ON c.id = r.home_club_id
         LEFT JOIN LATERAL (SELECT pl.name AS plan FROM memberships.membership_person o JOIN memberships.membership m ON m.id = o.membership_id JOIN catalog.plan pl ON pl.id = m.plan_id
           WHERE o.person_id = r.id ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id LIMIT 1) m ON true
         ORDER BY x.n",
    )
    .bind(asked.top(&app.pool).await?)
    .fetch_all(&app.pool)
    .await?;
    Ok(Json(ChoiceList::new(rows, q.limit())))
}
