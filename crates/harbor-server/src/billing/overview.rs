//! What the billing page opens with: where the money is and what waits for somebody.

use std::collections::HashMap;
use std::sync::LazyLock;

use axum::Json;
use axum::extract::{Query, State};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::by_itself::{self, BillingByItself};
use super::failures::{self, COLLECTS_UNTIL, ReturnRate, TO_ANSWER, WAITS_LONG};
use super::matching::{KEPT, LATE};
use super::runs::{RunFind, RunRow};
use super::tries::{self, LeftOutOfRun, StillOpen};
use super::{owed, payments, runs, settings};
use crate::app::App;
use crate::auth::Caller;
use crate::db::fixed;
use crate::error::{Error, Problem, Result};
use crate::lists::{Ask, Asked, Field, Holds, List, ListMarks, ListPlace};
use crate::moving_payments::nobody::{self, NobodyCharges};

#[derive(FromRow, Serialize, ToSchema)]
pub struct Waits {
    /// Accounts with something that is not paid, and all of it, with what is not due yet.
    pub debts: i64,
    pub debts_minor: i64,
    /// Debts whose steps have come to one that needs a person. After a change of the rules it takes some minutes until this is true again.
    pub needs_person: i64,
    pub write_offs: i64,
    /// Payments and refunds the provider has not answered for.
    pub unanswered: i64,
    /// Payments somebody should look at.
    pub look: i64,
    /// Payments that wait until a person decides what follows, and days that files of another system call paid.
    pub decide: i64,
    /// Of these, the ones the bank takes an answer for during less than three more days.
    pub answer_soon: i64,
    /// Payers whose payment the provider did not try, and whom nobody has looked at for a week.
    pub waits_long: i64,
    /// Payout lines and deposits that do not match.
    pub unmatched: i64,
    /// Billing runs that Harbor did not start or that paused by themselves, until a person decides.
    pub stopped: i64,
}

/// What the books say of the money. They are read for it, so it is only there for whoever asks with `sums=true`.
#[derive(FromRow, Serialize, ToSchema)]
pub struct BookSums {
    /// Taken this month, less what was given back.
    pub collected_minor: i64,
    /// Taken and not in the bank yet.
    pub on_the_way_minor: i64,
}

#[derive(Serialize, ToSchema)]
pub struct BillingOverview {
    pub currency: String,
    /// The first day of the month to bill next.
    pub next_month: NaiveDate,
    pub has_provider: bool,
    /// Set when nobody charges the members of this club, as far as Harbor knows.
    pub nobody_charges: Option<NobodyCharges>,
    /// What the club decided about the run that starts by itself.
    pub by_itself: BillingByItself,
    /// Set when bank debits come back too often, or nearly.
    pub returns: Option<ReturnRate>,
    /// Whoever a run left out because something went wrong, until they are billed or owe nothing for these days.
    pub left_out: Vec<LeftOutOfRun>,
    /// Members from another system when neither a file nor the club says until when that system billed them, so nobody knows what they owe for months before.
    pub no_last_day: i64,
    #[serde(flatten)]
    pub waits: Waits,
    pub sums: Option<BookSums>,
    pub runs: Vec<RunRow>,
}

/// The billing of one club in a line.
#[derive(FromRow, Serialize, ToSchema)]
pub struct ClubBilling {
    pub club_id: Uuid,
    pub club: String,
    pub currency: String,
    #[serde(flatten)]
    #[sqlx(flatten)]
    pub waits: Waits,
    /// Card and bank payments that no payout has named, though the provider usually needs less time.
    pub late: i64,
    /// Cash, checks and wires that are in no deposit, and what they come to.
    pub to_deposit: i64,
    pub to_deposit_minor: i64,
    pub last_payout_on: Option<NaiveDate>,
    /// What the club has not set up yet: `provider`, `address`, or `by_itself` when nobody has decided whether Harbor bills it by itself.
    pub missing: Vec<String>,
    /// Whoever a run left out because something went wrong, until they are billed or owe nothing for these days.
    #[sqlx(skip)]
    pub left_out: Vec<LeftOutOfRun>,
    /// Members from another system when neither a file nor the club says until when that system billed them, so nobody knows what they owe for months before.
    #[sqlx(skip)]
    pub no_last_day: i64,
    /// The newest billing run.
    #[sqlx(skip)]
    pub run: Option<RunRow>,
}

/// What waits at each club, a row for each. `{clubs}` is the ids of those that are asked for, or null for all of them, and
/// `{found}` who was not billed at each, from [`found`].
/// Everything here comes from a short list, so that it takes no longer when a club has years behind it.
fn waiting() -> String {
    let late = payments::late();
    format!(
        "SELECT c.id AS club_id, coalesce(o.n, 0) AS needs_person, coalesce(w.n, 0) AS write_offs, a.n + coalesce(r.n, 0) AS unanswered, l.n + coalesce(k.n, 0) AS look,
           coalesce(f.n, 0) + coalesce(j.n, 0) AS decide, coalesce(f.soon, 0) AS answer_soon, coalesce(g.n, 0) AS waits_long, coalesce(x.n, 0) + e.n AS unmatched, coalesce(q.n, 0) AS stopped, b.n AS late, h.n AS to_deposit, h.kept AS to_deposit_minor, coalesce(z.left_over, 0) + coalesce(({{found}}::jsonb -> c.id::text ->> 'older')::bigint, 0) AS left_over,
           coalesce(({{found}}::jsonb -> c.id::text ->> 'months')::bigint, 0) AS not_billed
         FROM platform.club c CROSS JOIN LATERAL (SELECT platform.local(now(), c.zone_moments, c.zone_offsets)::date AS today) day
         LEFT JOIN (SELECT d.club_id, count(*) AS n FROM billing.debt_case d JOIN billing.owing a ON a.account_id = d.account_id WHERE d.state = 'open' AND a.needs_person GROUP BY d.club_id) o ON o.club_id = c.id
         LEFT JOIN (SELECT d.club_id, count(*) AS n FROM billing.write_off w JOIN billing.debt_case d ON d.id = w.case_id WHERE w.state = 'asked' GROUP BY d.club_id) w ON w.club_id = c.id
         CROSS JOIN LATERAL (SELECT count(*) AS n FROM billing.payment WHERE club_id = c.id AND state IN ('sent', 'unknown') AND NOT (cause = 'link' AND state = 'sent')) a
         LEFT JOIN (SELECT p.club_id, count(*) AS n FROM billing.refund r JOIN billing.payment p ON p.id = r.payment_id WHERE r.state IN ('sent', 'unknown') GROUP BY p.club_id) r ON r.club_id = c.id
         CROSS JOIN LATERAL (SELECT count(*) AS n FROM billing.payment WHERE club_id = c.id AND look IS NOT NULL) l
         LEFT JOIN (SELECT p.club_id, count(*) AS n FROM (SELECT payment_id AS id FROM billing.dispute WHERE state = 'open' UNION SELECT id FROM billing.payment WHERE state IN ('sent', 'unknown', 'pending')) o
           JOIN billing.payment p ON p.id = o.id WHERE p.look IS NULL AND ({late} OR {COLLECTS_UNTIL} <= now()) GROUP BY p.club_id) k ON k.club_id = c.id
         LEFT JOIN (SELECT p.club_id, count(*) AS n, count(*) FILTER (WHERE f.answer_by > now() AND f.answer_by < now() + interval '3 days' AND {TO_ANSWER}) AS soon FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id
           WHERE f.lifted_at IS NULL AND f.next IN ('person', 'stop') GROUP BY p.club_id) f ON f.club_id = c.id
         LEFT JOIN (SELECT club_id, count(*) AS n FROM billing.days_in_question GROUP BY club_id) j ON j.club_id = c.id
         LEFT JOIN (SELECT p.club_id, count(DISTINCT f.account_id) AS n FROM billing.payment_failure f JOIN billing.payment p ON p.id = f.payment_id WHERE {WAITS_LONG} GROUP BY p.club_id) g ON g.club_id = c.id
         LEFT JOIN (SELECT v.club_id, count(*) AS n FROM billing.payout_line l JOIN billing.payout o ON o.id = l.payout_id JOIN billing.provider_account v ON v.id = o.provider_account_id
           WHERE l.problem IS NOT NULL AND l.settled_by IS NULL GROUP BY v.club_id) x ON x.club_id = c.id
         LEFT JOIN (SELECT club_id, count(*) AS n FROM billing.run WHERE by_itself AND (told_at IS NOT NULL OR refused) AND state IN ('ready', 'paused') GROUP BY club_id) q ON q.club_id = c.id
         CROSS JOIN LATERAL (SELECT count(*) AS n FROM billing.deposit WHERE club_id = c.id AND state = 'waiting') e
         CROSS JOIN LATERAL (SELECT count(*) AS n FROM billing.provider_account v JOIN billing.payout_usual u ON u.provider_account_id = v.id
           JOIN billing.not_banked n ON n.by_card AND n.provider_account_id = v.id AND n.taken_on < day.today - u.days JOIN billing.payment p ON p.id = n.payment_id
           CROSS JOIN LATERAL (SELECT n.taken_on AS on, day.today) t WHERE v.club_id = c.id AND {LATE} AND {KEPT} > 0) b
         CROSS JOIN LATERAL (SELECT count(*) AS n, coalesce(sum(kept), 0)::bigint AS kept
           FROM (SELECT {KEPT} AS kept FROM billing.not_banked n JOIN billing.payment p ON p.id = n.payment_id WHERE n.club_id = c.id AND NOT n.by_card) y WHERE kept > 0) h
         LEFT JOIN LATERAL (SELECT left_over FROM billing.run WHERE club_id = c.id AND kind = 'bill' AND state <> 'dropped' ORDER BY created_at DESC, id DESC LIMIT 1) z ON true
         WHERE {{clubs}}::uuid[] IS NULL OR c.id = ANY({{clubs}})"
    )
}

/// How many wait that the newest run does not count, and how many are to decide on under Months not billed, for each club that has some.
fn found(open: &HashMap<Uuid, StillOpen>) -> Value {
    let of = |o: &StillOpen| json!({ "older": o.older + o.no_last_day, "months": o.runs.iter().map(|l| l.payers).sum::<i64>() + o.no_last_day });
    open.iter().map(|(club, o)| (club.to_string(), of(o))).collect::<serde_json::Map<_, _>>().into()
}

/// What the club has not set up yet. Whether Harbor bills by itself is asked only where Harbor charges.
const MISSING: &str = "array_remove(ARRAY[
  CASE WHEN NOT EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = r.id AND state = 'on') THEN 'provider' END,
  CASE WHEN NOT EXISTS (SELECT 1 FROM billing.club_settings WHERE club_id = r.id AND address IS NOT NULL) THEN 'address' END,
  CASE WHEN NOT EXISTS (SELECT 1 FROM billing.by_itself WHERE club_id = r.id) AND NOT EXISTS (SELECT 1 FROM platform.run_by WHERE club_id = r.id AND area = 'payments' AND runner = 'there') THEN 'by_itself' END], NULL)";
const LAST_PAYOUT: &str =
    "(SELECT max(o.arrived_on) FROM billing.payout o JOIN billing.provider_account v ON v.id = o.provider_account_id WHERE v.club_id = r.id)";

/// All clubs in one go, or those that are named. The books are not read here.
async fn glances(db: &mut PgConnection, clubs: Option<Vec<Uuid>>) -> Result<Vec<ClubBilling>> {
    let at = if clubs.is_some() { "club_id = ANY($1)" } else { "true" };
    let sql = format!(
        "WITH owes AS (SELECT club_id, count(*) AS debts, sum(open_minor)::bigint AS minor FROM billing.owing WHERE open_minor > 0 AND {at} GROUP BY club_id)
         SELECT r.id AS club_id, r.name AS club, r.currency::text AS currency, w.*, coalesce(o.debts, 0) AS debts, coalesce(o.minor, 0) AS debts_minor, {LAST_PAYOUT} AS last_payout_on, {MISSING} AS missing
         FROM platform.club r JOIN ({waiting}) w ON w.club_id = r.id LEFT JOIN owes o ON o.club_id = r.id
         ORDER BY r.name, r.id",
        // `left_over` is not read here.
        waiting = waiting().replace("{clubs}", "$1").replace("{found}", "NULL"),
    );
    Ok(sqlx::query_as(fixed(sql)).bind(clubs).fetch_all(db).await?)
}

/// The billing of one club as the pages over many clubs show it.
#[derive(FromRow, Serialize, ToSchema)]
pub struct ClubBillingRow {
    pub id: Uuid,
    pub name: String,
    pub currency: String,
    /// Everything that waits for somebody: the next eight numbers, whoever the newest run left over, and whoever only an older run left out until they are billed or owe nothing for these days, and the members without a last billed day.
    pub waits: i64,
    /// Debts whose steps have come to one that needs a person.
    pub needs_person: i64,
    pub write_offs: i64,
    /// Payments and refunds the provider has not answered for.
    pub unanswered: i64,
    /// Payments somebody should look at.
    pub look: i64,
    /// Payments that wait until a person decides what follows, and days that files of another system call paid.
    pub decide: i64,
    /// Payout lines and deposits that do not match.
    pub unmatched: i64,
    /// Billing runs that Harbor did not start or that paused by themselves, until a person decides.
    pub stopped: i64,
    /// Card and bank payments that no payout has named, though the provider usually needs less time.
    pub late: i64,
    /// Of the payments that wait for a decision, the ones the bank takes an answer for during less than three more days.
    pub answer_soon: i64,
    /// Payers whose payment the provider did not try, and whom nobody has looked at for a week.
    pub waits_long: i64,
    /// Cash, checks and wires that are in no deposit, and what they come to.
    pub to_deposit: i64,
    pub to_deposit_minor: i64,
    pub last_payout_on: Option<NaiveDate>,
    /// What the club has not set up yet: `provider`, `address`, or `by_itself` when nobody has decided whether Harbor bills it by itself.
    pub missing: Vec<String>,
    /// Whoever a run left out because something went wrong, until they are billed or owe nothing for these days.
    #[sqlx(skip)]
    pub left_out: Vec<LeftOutOfRun>,
    /// Members from another system when neither a file nor the club says until when that system billed them, so nobody knows what they owe for months before.
    #[sqlx(skip)]
    pub no_last_day: i64,
    /// The newest billing run.
    #[sqlx(skip)]
    pub run: Option<RunRow>,
}

/// All clubs of a list together.
#[derive(Serialize, ToSchema)]
pub struct ClubsTogether {
    pub clubs: i64,
    /// Payout lines and deposits that do not match, and payments that no payout has named in time.
    pub to_match: i64,
    /// Clubs that have something left to set up.
    pub not_ready: i64,
}

#[derive(Serialize, ToSchema)]
pub struct ClubBillingPage {
    pub rows: Vec<ClubBillingRow>,
    /// Over all clubs that were asked for, with those a search leaves out. Only on the first page.
    pub all: Option<ClubsTogether>,
    #[serde(flatten)]
    pub place: ListPlace,
}

const WAITS: &str = "(w.needs_person + w.write_offs + w.unanswered + w.look + w.decide + w.unmatched + w.stopped + w.late + w.left_over)";

pub(crate) static CLUBS: LazyLock<List> = LazyLock::new(|| {
    let kept = |sql: String| -> &'static str { sql.leak() };
    let sort = |sql: String| -> &'static [&'static str] { vec![kept(sql)].leak() };
    let fields = vec![
        Field::new("name", Holds::Text).sort(&["lower(r.name)"]),
        Field::new("waits", Holds::Number).is(WAITS).empty(kept(format!("{WAITS} = 0"))).sort(sort(WAITS.into())),
        Field::new("not_billed", Holds::Number).is("w.not_billed").empty("w.not_billed = 0").sort(&["w.not_billed"]),
        Field::new("to_match", Holds::Number).is("w.unmatched + w.late").empty("w.unmatched + w.late = 0").sort(&["(w.unmatched + w.late)"]),
        Field::new("to_deposit", Holds::Number).is("w.to_deposit").empty("w.to_deposit = 0").sort(&["w.to_deposit"]),
        Field::new("last_payout", Holds::Day)
            .is(LAST_PAYOUT)
            .empty(kept(format!("{LAST_PAYOUT} IS NULL")))
            .sort(sort(format!("coalesce({LAST_PAYOUT}, '-infinity')"))),
        Field::new("missing", Holds::OneOf(&["provider", "address", "by_itself"]))
            .is(kept(format!("{MISSING} && {{}}")))
            .empty(kept(format!("{MISSING} = '{{}}'::text[]")))
            .sort(sort(format!("cardinality({MISSING})::bigint"))),
    ];
    List {
        name: "billing/clubs",
        from: kept(format!("platform.club r JOIN ({}) w ON w.club_id = r.id", waiting().replace("{clubs}", "{at}"))),
        mine: "r.id = ANY({})",
        at: "r.id = ANY({})",
        many: None,
        search: "lower(r.name) LIKE {}",
        short: "",
        fields: fields.leak(),
        usual: "-waits,name",
        sums: &[],
    }
});

async fn asked(app: &App, ask: &Ask, mine: Option<Vec<Uuid>>) -> Result<(Asked, HashMap<Uuid, StillOpen>)> {
    let mut db = app.pool.acquire().await?;
    let asked = CLUBS.read(&mut db, ask, mine).await?;
    let open = tries::still_open(&mut db, asked.clubs().map(Vec::as_slice)).await?;
    Ok((asked.with(found(&open)), open))
}

/// What stands at each of these clubs, without its runs. None is every club.
async fn lines(db: &mut PgConnection, clubs: Option<&[Uuid]>, open: &HashMap<Uuid, StillOpen>) -> Result<Vec<ClubBillingRow>> {
    let sql = format!(
        "SELECT r.id, r.name, r.currency::text AS currency, {WAITS} AS waits, w.needs_person, w.write_offs, w.unanswered, w.look, w.decide, w.answer_soon, w.waits_long, w.unmatched, w.stopped, w.late, w.to_deposit, w.to_deposit_minor,
           {LAST_PAYOUT} AS last_payout_on, {MISSING} AS missing
         FROM platform.club r JOIN ({}) w ON w.club_id = r.id",
        waiting().replace("{clubs}", "$1").replace("{found}", "$2")
    );
    Ok(sqlx::query_as(fixed(sql)).bind(clubs).bind(found(open)).fetch_all(db).await?)
}

/// These clubs in their order, each with its newest run and whoever was left out.
async fn whole(db: &mut PgConnection, mut every: Vec<ClubBillingRow>, open: &mut HashMap<Uuid, StillOpen>, ids: Vec<Uuid>) -> Result<Vec<ClubBillingRow>> {
    let mut rows: Vec<ClubBillingRow> = ids.iter().filter_map(|id| every.iter().position(|c| c.id == *id).map(|n| every.swap_remove(n))).collect();
    let mut runs = runs::newest(db, Some(ids)).await?;
    for row in &mut rows {
        let open = open.remove(&row.id).unwrap_or_default();
        (row.left_out, row.no_last_day) = (open.runs, open.no_last_day);
        row.run = runs.iter().position(|r| r.club_id == row.id).map(|n| runs.swap_remove(n));
    }
    Ok(rows)
}

/// What the list has to know of these clubs before it is asked.
pub(crate) async fn known(db: &mut PgConnection, clubs: Option<&[Uuid]>) -> Result<Value> {
    Ok(found(&tries::still_open(db, clubs).await?))
}

/// The same rows for a file.
pub(crate) async fn rows_in_words(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Value>> {
    let mut open = tries::still_open(&mut *db, Some(ids)).await?;
    let every = lines(&mut *db, Some(ids), &open).await?;
    let rows = whole(db, every, &mut open, ids.to_vec()).await?.into_iter().map(|c| {
        let month = |day: NaiveDate| day.format("%Y-%m").to_string();
        let run = c.run.as_ref();
        // One that Harbor starts by itself only waits for somebody when something is wrong.
        let state = run.map(|r| match r.state.as_str() {
            "ready" if r.by_itself && r.due_at.is_some() => {
                if r.stopped.is_some() || r.needs_approval && r.approved_by.is_none() { "waits" } else { "starts" }
            }
            other => other,
        });
        let first = [
            (c.no_last_day, "member has no last billed day", "members have no last billed day"),
            (c.stopped, "billing run waits for a person", "billing runs wait for a person"),
            (c.answer_soon, "dispute to answer within three days", "disputes to answer within three days"),
            (c.waits_long, "payer has waited for more than a week", "payers have waited for more than a week"),
            (c.needs_person, "payer needs a call", "payers need a call"),
            (c.decide, "payment to decide on", "payments to decide on"),
            (c.write_offs, "write off to approve", "write offs to approve"),
            (c.unanswered, "charge has no answer from the provider", "charges have no answer from the provider"),
            (c.look, "payment to look at", "payments to look at"),
            (c.unmatched, "line in a payout that does not match", "lines in payouts that do not match"),
            (c.late, "payment in no payout yet", "payments in no payout yet"),
            (run.and_then(|r| r.left_over).unwrap_or(0).into(), "payer to look at in the newest run", "payers to look at in the newest run"),
        ];
        let first = first.iter().filter(|w| w.0 > 0).map(|(n, one, more)| format!("{n} {}", if *n == 1 { one } else { more }));
        let left = c.left_out.iter().map(|l| format!("{} not billed for {}", if l.payers == 1 { "1 payer was".into() } else { format!("{} payers were", l.payers) }, month(l.month)));
        let first: Vec<String> = left.chain(first).collect();
        let needs: Vec<&str> = c
            .missing
            .iter()
            .map(|m| match m.as_str() {
                "provider" => "a payment provider",
                "address" => "an address for invoices",
                _ => "a decision about monthly billing",
            })
            .collect();
        let mut months: Vec<String> = c.left_out.iter().map(|l| month(l.month)).collect();
        months.dedup();
        if c.no_last_day > 0 {
            months.push(format!("{} without a last billed day", if c.no_last_day == 1 { "1 member".into() } else { format!("{} members", c.no_last_day) }));
        }
        json!({
            "name": c.name, "currency": c.currency, "waits": c.waits, "first": first.join(", "), "month": run.map(|r| month(r.period_start)), "state": state,
            "payers": run.map(|r| r.payers), "total_minor": run.map(|r| r.total_minor), "not_billed": c.left_out.iter().map(|l| l.payers).sum::<i64>() + c.no_last_day, "months": months.join(", "),
            "unmatched": c.unmatched, "late": c.late, "last_payout_on": c.last_payout_on, "to_deposit_minor": c.to_deposit_minor, "needs": needs.join(", "),
        })
    });
    Ok(rows.collect())
}

/// The billing of many clubs, a page at a time. Those where something waits for somebody come first.
#[utoipa::path(get, path = "/v1/billing/clubs/page", operation_id = "pageBillingClubs", tag = "Billing", params(Ask),
    responses((status = 200, body = ClubBillingPage), (status = 422, body = Problem)))]
pub async fn page(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ClubBillingPage>> {
    let mine = caller.clubs("billing.read")?;
    let (asked, mut open) = asked(&app, &ask, mine).await?;
    let (ids, place) = asked.page(&app.pool).await?;
    let mut db = app.pool.acquire().await?;
    // All of them at once, since the first page also says what they come to together.
    let every = lines(&mut db, asked.clubs().map(Vec::as_slice), &open).await?;
    let all = place.total.is_some().then(|| ClubsTogether {
        clubs: every.len() as i64,
        to_match: every.iter().map(|c| c.unmatched + c.late).sum(),
        not_ready: every.iter().filter(|c| !c.missing.is_empty()).count() as i64,
    });
    let rows = whole(&mut db, every, &mut open, ids).await?;
    Ok(Json(ClubBillingPage { rows, all, place }))
}

/// Places spread over the clubs, for moving through them quickly.
#[utoipa::path(get, path = "/v1/billing/clubs/marks", operation_id = "markBillingClubs", tag = "Billing", params(Ask),
    responses((status = 200, body = ListMarks), (status = 422, body = Problem)))]
pub async fn marks(State(app): State<App>, caller: Caller, ask: Ask) -> Result<Json<ListMarks>> {
    let mine = caller.clubs("billing.read")?;
    let (asked, _) = asked(&app, &ask, mine).await?;
    Ok(Json(asked.marks(&app.pool).await?))
}

/// Compares what is kept about payments that are not in the bank with the payments and payouts, and puts right what differs.
pub(super) async fn check_banked(app: &App, club: Uuid) -> Result<()> {
    let mended: i64 = sqlx::query_scalar("SELECT billing.mend_banked($1)").bind(club).fetch_one(&app.pool).await?;
    if mended > 0 {
        tracing::error!(alarm = "not_banked", %club, mended, "the list of payments that are not in the bank was not what the payouts say, and is put right");
    }
    Ok(())
}

/// The billing of every club, each with its newest run and what waits there. With more than a few clubs ask for
/// `/v1/billing/clubs/page`, which gives them a page at a time, those where something waits first.
#[utoipa::path(get, path = "/v1/billing/clubs", operation_id = "listBillingClubs", tag = "Billing", responses((status = 200, body = [ClubBilling])))]
pub async fn clubs(State(app): State<App>, caller: Caller) -> Result<Json<Vec<ClubBilling>>> {
    let own = caller.clubs("billing.read")?;
    let mut db = app.pool.acquire().await?;
    let mut clubs = glances(&mut db, own.clone()).await?;
    let mut open = tries::still_open(&mut db, own.as_deref()).await?;
    let mut runs = runs::newest(&mut db, own).await?;
    for club in &mut clubs {
        let open = open.remove(&club.club_id).unwrap_or_default();
        (club.left_out, club.no_last_day) = (open.runs, open.no_last_day);
        club.run = runs.iter().position(|r| r.club_id == club.club_id).map(|n| runs.swap_remove(n));
    }
    Ok(Json(clubs))
}

/// `first` is the first day of the month there. A line from before clubs had books of their own says by its payer which club it is about.
async fn sums(db: &mut PgConnection, club: Uuid, first: NaiveDate) -> Result<BookSums> {
    Ok(sqlx::query_as(
        "SELECT coalesce(sum(amount_minor) FILTER (WHERE entry_date >= $2 AND kind IN ('payment', 'refund')), 0)::bigint AS collected_minor,
           coalesce(sum(amount_minor) FILTER (WHERE ledger_code IN ('clearing', 'undeposited')), 0)::bigint AS on_the_way_minor
         FROM (SELECT e.amount_minor, e.ledger_code, e.entry_date, t.kind FROM billing.ledger_entry e LEFT JOIN billing.ledger_txn t ON t.id = e.txn_id
             WHERE e.club_id = $1 AND e.ledger_code IN ('clearing', 'undeposited', 'bank', 'unmatched')
           UNION ALL SELECT l.amount_minor, l.ledger_code, l.entry_date, l.kind FROM billing.ledger_entry e JOIN billing.ledger_line l ON l.id = e.id
             WHERE e.club_id IS NULL AND l.club_id = $1 AND e.ledger_code IN ('clearing', 'undeposited', 'bank', 'unmatched')) x",
    )
    .bind(club)
    .bind(first)
    .fetch_one(db)
    .await?)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Glance {
    pub club_id: Uuid,
    /// True for `sums` as well, which take longer the more the club has in its books.
    #[serde(default)]
    pub sums: bool,
}

/// A club's billing at a glance.
#[utoipa::path(get, path = "/v1/billing", operation_id = "readBilling", tag = "Billing", params(Glance), responses((status = 200, body = BillingOverview)))]
pub async fn read(State(app): State<App>, caller: Caller, Query(q): Query<Glance>) -> Result<Json<BillingOverview>> {
    caller.need_at("billing.read", q.club_id)?;
    let mut db = app.pool.acquire().await?;
    let club = settings::club(&mut db, q.club_id).await?;
    let first = owed::month_of(club.today).0;
    let waits = glances(&mut db, Some(vec![club.id])).await?.pop().ok_or_else(|| Error::not_found("club"))?.waits;
    let last: Option<NaiveDate> = sqlx::query_scalar("SELECT max(period_start) FROM billing.run WHERE club_id = $1 AND kind = 'bill' AND state = 'done'")
        .bind(club.id)
        .fetch_one(&mut *db)
        .await?;
    let has_provider: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM billing.provider_account WHERE club_id = $1 AND state = 'on')")
        .bind(club.id)
        .fetch_one(&mut *db)
        .await?;
    let by_itself = by_itself::about(&mut db, club.id).await?;
    let nobody_charges = nobody::found(&mut db, Some(&[club.id])).await?.pop();
    let returns = failures::rates(&mut db, Some(&[club.id])).await?.into_iter().find(|r| r.warning);
    let StillOpen { runs: left_out, no_last_day, .. } = tries::still_open(&mut db, Some(&[club.id])).await?.remove(&club.id).unwrap_or_default();
    let sums = if q.sums { Some(sums(&mut db, club.id, first).await?) } else { None };
    drop(db);
    let Json(runs) = runs::list(State(app), caller, Query(RunFind { club_id: Some(club.id), kind: Some("bill".into()) })).await?;
    let next_month = last.map_or(first, |l| l + chrono::Months::new(1)).max(first);
    Ok(Json(BillingOverview {
        currency: club.currency,
        next_month,
        has_provider,
        nobody_charges,
        by_itself,
        returns,
        left_out,
        no_last_day,
        waits,
        sums,
        runs,
    }))
}
