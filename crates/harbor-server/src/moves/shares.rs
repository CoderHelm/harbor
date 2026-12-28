//! Bills that several people or companies pay together: what a system has to be told about them
//! before it bills again, and the parts that neither system has billed.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::{money, tax};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::turn::{Turn, turn};
use super::{MoveRow, Why, csv_file, handed_out, hold, joins, noted, one};
use crate::app::App;
use crate::auth::Caller;
use crate::billing::invoices::{self, Invoice, Line, New};
use crate::billing::{payments, settings};
use crate::change::{Answer, begin_change};
use crate::error::{Error, Problem, Result, Sent};

/// The shared bills of a switch, and a mark that is another one as soon as anything on the list is.
#[derive(Debug, Serialize, ToSchema)]
pub struct SharedBills {
    pub mark: String,
    pub shares: Vec<SharedBill>,
}

/// What one of several payers pays of one membership.
#[derive(Debug, Serialize, ToSchema)]
pub struct SharedBill {
    pub membership_id: Uuid,
    pub plan: String,
    /// The person or the company.
    pub payer_id: Uuid,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    /// Their number in the current system.
    pub old_id: Option<String>,
    pub payer: String,
    /// Such as `33 percent`, `13.33 USD` or `the rest`.
    pub pays: String,
    /// Their part of the plan for one whole period, at the price of today, on the first day of a part that begins later.
    pub amount_minor: i64,
    pub whole_minor: i64,
    pub currency: String,
    #[serde(rename = "from")]
    pub from: Option<NaiveDate>,
    /// The last day they pay it.
    pub to: Option<NaiveDate>,
}

#[derive(FromRow)]
struct Held {
    membership_id: Uuid,
    plan: String,
    payer: Uuid,
    person_id: Option<Uuid>,
    old_id: Option<String>,
    name: String,
    own: bool,
    company_share: bool,
    rest: bool,
    made_at: Option<DateTime<Utc>>,
    split_id: Option<Uuid>,
    share_ppm: Option<i32>,
    fixed_minor: Option<i64>,
    whole: i64,
    currency: String,
    starts_on: Option<NaiveDate>,
    ends_on: Option<NaiveDate>,
    today: NaiveDate,
}

/// What each of them pays, by the rule of a billing run: the parts in the order they were set up, then
/// whoever has the rest, and what is still left goes to the membership's own payer. It is worked out for
/// today, for the first day of a part that begins later, and for the last day of one that has ended.
fn sums(held: &[Held], today: NaiveDate) -> Vec<i64> {
    let wanted = |h: &Held| match (h.share_ppm, h.fixed_minor) {
        // A company's side is rounded down, as on its bill.
        (Some(ppm), _) if h.company_share => (i128::from(h.whole) * i128::from(ppm)).div_euclid(1_000_000) as i64,
        (Some(ppm), _) => tax::part(h.whole, i64::from(ppm), 1_000_000),
        (None, fixed) => fixed.unwrap_or(0),
    };
    let on = |h: &Held, day: NaiveDate| h.starts_on.is_none_or(|d| d <= day) && h.ends_on.is_none_or(|d| d >= day);
    let one = |n: usize| {
        let h = &held[n];
        let day = match (h.starts_on, h.ends_on) {
            (Some(first), _) if first > today => first,
            (_, Some(last)) if last < today => last,
            _ => today,
        };
        let mut all: Vec<usize> = (0..held.len()).filter(|o| held[*o].membership_id == h.membership_id && on(&held[*o], day)).collect();
        // The own payer has a row without days as well, which is about today.
        if all.iter().any(|o| held[*o].own && held[*o].starts_on.is_some()) {
            all.retain(|o| !held[*o].own || held[*o].starts_on.is_some());
        }
        all.sort_by_key(|o| (held[*o].rest, held[*o].rest && held[*o].own, held[*o].made_at, held[*o].split_id));
        let (mut left, mut paid) = (h.whole.max(0), 0);
        for o in all {
            let part = if held[o].rest { left } else { wanted(&held[o]).clamp(0, left) };
            left -= part;
            if o == n {
                paid = part;
            }
        }
        if h.own { paid + left } else { paid }
    };
    (0..held.len()).map(one).collect()
}

/// Every membership in a turn that more than one pays, with a row for each of them. A share that ended
/// since the switch is on it too, because the current system may still have it, and so is one that begins later.
pub(super) async fn told(db: &mut PgConnection, about: &MoveRow, turn: &Turn) -> Result<SharedBills> {
    let held: Vec<Held> = sqlx::query_as(
        "WITH w AS (
           SELECT membership_id, payer, person_id, name, sorted_by, own, company_share, rest, share_ppm, fixed_minor, made_at, split_id, starts_on, ends_on FROM platform.who_pays($1)
           UNION ALL
           SELECT m.id, coalesce(p.id, co.id, a.id), p.id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name'), lower(coalesce(p.last_name || ' ' || p.first_name, co.name)),
             true, false, false, s.share_ppm, s.amount_minor, s.created_at, s.id, s.starts_on, s.ends_on
           FROM billing.split s JOIN memberships.membership m ON m.id = s.membership_id AND m.account_id = s.account_id JOIN billing.account a ON a.id = s.account_id
           LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id
           WHERE m.club_id = $1 AND NOT (s.starts_on <= (SELECT platform.today($1)) AND (s.ends_on IS NULL OR s.ends_on >= (SELECT platform.today($1)))))
         SELECT * FROM (
           SELECT w.membership_id, c.name AS plan, w.payer, w.person_id, w.name, w.own, w.sorted_by, w.company_share, w.rest, w.made_at, w.split_id, w.share_ppm, w.fixed_minor, w.starts_on, w.ends_on,
             (SELECT source_key FROM platform.import_record r WHERE r.source = $3 AND r.file = 'people' AND r.target_id = w.person_id LIMIT 1) AS old_id,
             coalesce((SELECT x.amount_minor FROM memberships.price_on(m.id, (SELECT platform.today($1))) x), 0) AS whole,
             o.currency::text AS currency, (SELECT platform.today($1)) AS today, count(*) OVER (PARTITION BY m.id) > 1 AS shared, lower(p.last_name || ' ' || p.first_name) AS member
           FROM w JOIN memberships.membership m ON m.id = w.membership_id JOIN billing.account o ON o.id = m.account_id JOIN catalog.plan c ON c.id = m.plan_id
           LEFT JOIN people.person p ON p.id = o.person_id
           WHERE m.state <> 'ended' AND (w.ends_on IS NULL OR w.ends_on >= least((SELECT platform.today($1)), (SELECT platform.local($4::timestamptz, zone_moments, zone_offsets)::date FROM platform.club WHERE id = $1)))
             AND CASE WHEN $2 = 'people' THEN EXISTS (SELECT 1 FROM platform.person_here h WHERE h.turn_id = $5 AND h.person_id = o.person_id)
               ELSE NOT EXISTS (SELECT 1 FROM platform.person_here h WHERE h.person_id = o.person_id AND h.club_id = $1 AND h.ended_at IS NULL) END) x
         WHERE shared ORDER BY member, membership_id, own DESC, sorted_by, payer, starts_on",
    )
    .bind(about.club()?)
    .bind(&turn.what)
    .bind(about.source()?)
    .bind(turn.switched_at)
    .bind(turn.id)
    .fetch_all(db)
    .await?;
    let Some(today) = held.first().map(|h| h.today) else { return Ok(SharedBills { mark: String::new(), shares: Vec::new() }) };
    let sums = sums(&held, today);
    let shares: Vec<SharedBill> = held
        .iter()
        .zip(sums)
        .map(|(h, amount_minor)| SharedBill {
            membership_id: h.membership_id,
            plan: h.plan.clone(),
            payer_id: h.payer,
            person_id: h.person_id,
            old_id: h.old_id.clone(),
            payer: h.name.clone(),
            pays: match (h.rest, h.share_ppm, h.fixed_minor) {
                (true, ..) => "the rest".into(),
                (_, Some(ppm), _) => format!("{} percent", f64::from(ppm) / 10_000.0),
                (_, None, fixed) => format!("{} {}", money::format(fixed.unwrap_or(0), &h.currency), h.currency),
            },
            amount_minor,
            whole_minor: h.whole,
            currency: h.currency.clone(),
            from: h.starts_on,
            to: h.ends_on,
        })
        .collect();
    let mark = hex::encode(&Sha256::digest(serde_json::to_vec(&shares).map_err(|e| Error::Broken(e.into()))?)[..12]);
    Ok(SharedBills { mark, shares })
}

/// Bills that several pay together, which the current system has to know before this goes back to it.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/shares", operation_id = "listSharedBills", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, body = SharedBills)))]
pub async fn list(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Json<SharedBills>> {
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = turn(&mut db, id, at).await?;
    Ok(Json(told(&mut db, &about, &at).await?))
}

/// The same as a spreadsheet, for whoever types them in there.
#[utoipa::path(get, path = "/v1/moves/{id}/turns/{turn}/shares.csv", operation_id = "sharedBillsFile", tag = "Moving data", params(("id" = Uuid, Path), ("turn" = Uuid, Path)), responses((status = 200, content_type = "text/csv", body = String)))]
pub async fn file(State(app): State<App>, caller: Caller, Path((id, at)): Path<(Uuid, Uuid)>) -> Result<Response> {
    caller.need("billing.read")?;
    caller.proved_person()?;
    let mut db = app.pool.acquire().await?;
    let about = one(&mut db, &caller, "billing.read", id).await?;
    let at = turn(&mut db, id, at).await?;
    let day = |d: Option<NaiveDate>| d.map(|d| d.to_string()).unwrap_or_default();
    let shares = told(&mut db, &about, &at).await?.shares;
    handed_out(&mut db, &caller, id, "shared bills", Some(shares.len())).await?;
    csv_file(
        "shared-bills.csv",
        &["membership", "plan", "number", "payer", "pays", "amount", "of", "currency", "from", "to"],
        shares.into_iter().map(|s| {
            let (part, whole) = (money::format(s.amount_minor, &s.currency), money::format(s.whole_minor, &s.currency));
            vec![s.membership_id.to_string(), s.plan, s.old_id.unwrap_or_default(), s.payer, s.pays, part, whole, s.currency, day(s.from), day(s.to)]
        }),
    )
}

/// What has to happen before Harbor may bill from the files of a system, because it is still open who shares a bill.
/// Nothing when that is settled. A reason this does not know counts as open.
pub(super) async fn unsettled(db: &mut PgConnection, source: Option<&str>) -> Result<Option<String>> {
    let why: Option<String> = sqlx::query_scalar("SELECT platform.shares_open($1)").bind(source).fetch_one(&mut *db).await?;
    let Some(why) = why else { return Ok(None) };
    Ok(Some(match why.as_str() {
        "no_import" => "Harbor does not know who shares a bill, because no complete import is in. Load all files of your current system.".into(),
        "not_checked" => "The last import is from before Harbor looked at shared bills. Load all files of your current system again.".into(),
        "not_said" => {
            "No file says who shares a bill. If somebody does, send membership_payers.csv with all other files. If nobody does, open the last import and say so there.".into()
        }
        "file_missing" => {
            "An earlier import said who shares a bill, and the last one does not. Load all files again, with membership_payers.csv.".into()
        }
        "shown" => {
            let seen: Vec<String> = sqlx::query_scalar(
                "SELECT DISTINCT a.id FROM platform.import_batch b CROSS JOIN LATERAL jsonb_array_elements_text(b.shares -> 'against') a(id)
                 WHERE b.source = $1 AND b.state = 'done' AND b.finished_at >= (SELECT max(finished_at) FROM platform.import_batch WHERE source = $1 AND state = 'done' AND whole) ORDER BY 1",
            )
            .bind(source)
            .fetch_all(db)
            .await?;
            let some = seen.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
            let more = if seen.len() > 5 { format!(" and {} more", seen.len() - 5) } else { String::new() };
            format!("Payments or invoices show more than one payer for these memberships: {some}{more}. Load all files again, with membership_payers.csv, which says who pays how much.")
        }
        other => format!("Harbor cannot tell who shares a bill ({other}). Load all files of your current system again before you go on."),
    }))
}

/// The import under which a person can write that nobody shares a bill, when that is what is missing.
pub(super) async fn where_to_say(db: &mut PgConnection, source: Option<&str>) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM platform.import_batch WHERE source = $1 AND state = 'done' AND whole AND platform.shares_open($1) = 'not_said'
         ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(source)
    .fetch_optional(db)
    .await?)
}

/// Refuses until it is settled who shares a bill. After the switch no file changes who pays any more.
pub(super) async fn settled(db: &mut PgConnection, about: &MoveRow) -> Result<()> {
    unsettled(db, about.source.as_deref()).await?.map_or(Ok(()), |why| Err(Error::conflict(why)))
}

/// Refuses to go back until a person has said that the current system knows of every shared bill.
pub(super) async fn were_told(db: &mut PgConnection, about: &MoveRow, turn: &Turn, said: Option<&str>) -> Result<usize> {
    if turn.rehearsal || turn.what == "classes" {
        return Ok(0);
    }
    let SharedBills { mark, shares } = told(db, about, turn).await?;
    match said {
        _ if shares.is_empty() => Ok(0),
        Some(m) if m == mark => Ok(shares.len()),
        Some(_) => Err(Error::conflict(
            "Something changed on the list of shared bills since you read it. Go through it again, then say that your current system has them.",
        )),
        None => Err(Error::conflict(
            "Several people pay one bill together, and your current system has to know who pays what. Go through the list of shared bills there first, then say that it has them.",
        )),
    }
}

/// The part of a bill that one payer still owes, because the previous system billed only somebody else's part.
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct OpenPart {
    pub id: Uuid,
    pub membership_id: Uuid,
    pub plan: String,
    pub account_id: Uuid,
    /// Nothing for a company.
    pub person_id: Option<Uuid>,
    pub payer: String,
    #[serde(rename = "from")]
    #[sqlx(rename = "first_day")]
    pub from: NaiveDate,
    #[serde(rename = "to")]
    #[sqlx(rename = "last_day")]
    pub to: NaiveDate,
    pub amount_minor: i64,
    pub currency: String,
    /// What the answer rested on that somebody else's part was billed there.
    pub because: String,
    /// `open`, `billed` or `waived`.
    pub state: String,
    pub invoice_id: Option<Uuid>,
    /// Why it was let go.
    pub reason: Option<String>,
    pub settled_by: Option<String>,
}

/// One line of the bill a part becomes.
#[derive(Serialize, Deserialize)]
struct PartLine {
    description: String,
    detail: Option<String>,
    amount_minor: i64,
    tax_category: String,
    ledger_code: String,
    plan_id: Option<Uuid>,
    person_id: Option<Uuid>,
}

const PARTS: &str = "SELECT x.id, x.membership_id, c.name AS plan, x.account_id, a.person_id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'A payer without a name') AS payer,
     x.first_day, x.last_day, x.amount_minor, x.currency::text AS currency, x.because, CASE WHEN x.invoice_id IS NOT NULL THEN 'billed' WHEN x.waived_why IS NOT NULL THEN 'waived' ELSE 'open' END AS state,
     x.invoice_id, x.waived_why AS reason, x.settled_by ->> 'name' AS settled_by
   FROM platform.move_part x JOIN memberships.membership m ON m.id = x.membership_id JOIN catalog.plan c ON c.id = m.plan_id JOIN billing.account a ON a.id = x.account_id
   LEFT JOIN people.person p ON p.id = a.person_id LEFT JOIN people.company co ON co.id = a.company_id WHERE x.move_id = $1";

/// Keeps the parts of a bill that the previous system did not bill, for a person to bill or to let go.
/// `billed` are the payers it did bill. Called before the days are kept as billed there.
pub(super) async fn keep(db: &mut PgConnection, about: &MoveRow, turn: Uuid, days: (Uuid, NaiveDate, NaiveDate), billed: &[Uuid], because: &str) -> Result<()> {
    let (membership, from, to) = days;
    let club = about.club()?;
    let owed = joins::owed_now(db, club, &[membership]).await?;
    let currency = owed.iter().flat_map(|o| &o.lines).map(|l| l.currency.clone()).next().unwrap_or_default();
    let parts = joins::parts_for_good(db, club, &owed).await?;
    if billed.is_empty() || billed.iter().any(|b| !parts.iter().any(|p| p.payer == *b)) {
        return Err(Error::invalid("only", "Choose who was billed there from the ones who pay this bill."));
    }
    for p in parts {
        if p.minor <= 0 || billed.contains(&p.payer) {
            continue;
        }
        let line = |l: Line| PartLine {
            description: l.description,
            detail: l.detail,
            amount_minor: l.amount_minor,
            tax_category: l.tax_category,
            ledger_code: l.ledger_code,
            plan_id: l.plan_id,
            person_id: l.person_id,
        };
        let lines: Vec<PartLine> = p.lines.into_iter().map(line).collect();
        sqlx::query(
            "INSERT INTO platform.move_part (id, move_id, turn_id, membership_id, account_id, first_day, last_day, amount_minor, currency, because, lines)
             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11
             WHERE NOT EXISTS (SELECT 1 FROM platform.move_part WHERE membership_id = $4 AND account_id = $5 AND first_day = $6 AND waived_why IS NULL)",
        )
        .bind(Uuid::now_v7())
        .bind(about.id)
        .bind(turn)
        .bind(membership)
        .bind(p.account)
        .bind(from)
        .bind(to)
        .bind(p.minor)
        .bind(&currency)
        .bind(because)
        .bind(sqlx::types::Json(lines))
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

/// How many parts of bills nobody has billed or let go.
pub(super) async fn open(db: &mut PgConnection, move_id: Uuid) -> Result<i64> {
    Ok(sqlx::query_scalar("SELECT count(*) FROM platform.move_part WHERE move_id = $1 AND invoice_id IS NULL AND waived_why IS NULL")
        .bind(move_id)
        .fetch_one(db)
        .await?)
}

/// Parts of bills that the previous system left out. Each stays open until it is billed or somebody lets it go.
#[utoipa::path(get, path = "/v1/moves/{id}/parts", operation_id = "listOpenParts", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [OpenPart])))]
pub async fn parts(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<OpenPart>>> {
    let mut db = app.pool.acquire().await?;
    one(&mut db, &caller, "billing.read", id).await?;
    let sql = format!("{PARTS} ORDER BY x.settled_at IS NOT NULL, lower(coalesce(p.last_name, co.name)), lower(p.first_name), x.id");
    Ok(Json(sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_all(&mut *db).await?))
}

async fn held(db: &mut PgConnection, move_id: Uuid, part: Uuid) -> Result<OpenPart> {
    sqlx::query("SELECT 1 FROM platform.move_part WHERE id = $1 FOR UPDATE").bind(part).execute(&mut *db).await?;
    let found: Option<OpenPart> = sqlx::query_as(crate::db::fixed(format!("{PARTS} AND x.id = $2"))).bind(move_id).bind(part).fetch_optional(db).await?;
    let found = found.ok_or_else(|| Error::not_found("part"))?;
    match found.state.as_str() {
        "open" => Ok(found),
        "billed" => Err(Error::conflict("Harbor has billed this part already.")),
        _ => Err(Error::conflict("Somebody let this part go already.")),
    }
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct BillOpenPart {
    /// Yes, the previous system has not billed this part and will not.
    pub not_billed_elsewhere: bool,
}

/// Bill a part that the previous system left out. It is billed once.
#[utoipa::path(post, path = "/v1/moves/{id}/parts/{part}/bill", operation_id = "billOpenPart", tag = "Moving data", params(("id" = Uuid, Path), ("part" = Uuid, Path)), request_body = BillOpenPart,
    responses((status = 201, body = Invoice), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn bill(
    State(app): State<App>,
    caller: Caller,
    Path((id, part)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<BillOpenPart>,
) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    if !body.not_billed_elsewhere {
        return Err(Error::invalid("not_billed_elsewhere", "Make sure first that the other system has not billed it."));
    }
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/parts/{part}/bill"));
    let tx = &mut change.tx;
    let about = hold(tx, &caller, "billing.write", id).await?;
    let open = held(tx, id, part).await?;
    let club = settings::club(tx, about.club()?).await?;
    let payer = invoices::hold(tx, open.account_id).await?;
    sqlx::query("SELECT platform.steady()").execute(&mut **tx).await?;
    if !payments::may_charge(tx, open.account_id).await? {
        return Err(Error::conflict(payments::NOT_OURS));
    }
    let saved: sqlx::types::Json<Vec<PartLine>> =
        sqlx::query_scalar("SELECT lines FROM platform.move_part WHERE id = $1").bind(part).fetch_one(&mut **tx).await?;
    let days = format!("{} to {}", open.from.format("%b %-d, %Y"), open.to.format("%b %-d, %Y"));
    let line = |(n, l): (usize, PartLine)| Line {
        description: l.description,
        detail: Some(l.detail.map_or_else(|| days.clone(), |d| format!("{days}, {d}"))),
        amount_minor: l.amount_minor,
        tax_category: l.tax_category,
        ledger_code: l.ledger_code,
        membership_id: Some(open.membership_id),
        plan_id: l.plan_id,
        person_id: l.person_id,
        period: None,
        days: None,
        once_key: Some(format!("part:{part}:{n}")),
        fixed: None,
    };
    let lines = saved.0.into_iter().enumerate().map(line).collect();
    let actor = caller.actor();
    let new = New { lines, due_on: None, period: None, run_id: None, taxed_on: open.from, actor: &actor };
    let made = invoices::issue(tx, &club, &payer, new).await?;
    sqlx::query("UPDATE platform.move_part SET invoice_id = $2, settled_by = $3, settled_at = now() WHERE id = $1")
        .bind(part)
        .bind(made.id)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let what =
        json!({ "part": part, "invoice_id": made.id, "membership_id": open.membership_id, "amount_minor": open.amount_minor, "currency": open.currency });
    noted(tx, &actor, "move.part_billed", id, open.person_id, None, Some(what)).await?;
    let invoice = invoices::one(tx, made.id).await?;
    let answer = Answer::new(StatusCode::CREATED, 1, &invoice)?;
    change.finish(&app, answer).await
}

/// Let a part go that nobody has billed. Your name and the reason stay with it.
#[utoipa::path(post, path = "/v1/moves/{id}/parts/{part}/waive", operation_id = "waiveOpenPart", tag = "Moving data", params(("id" = Uuid, Path), ("part" = Uuid, Path)), request_body = Why,
    responses((status = 200, body = OpenPart), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn waive(State(app): State<App>, caller: Caller, Path((id, part)): Path<(Uuid, Uuid)>, headers: HeaderMap, body: Sent<Why>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let why = body.text()?.to_string();
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/moves/{id}/parts/{part}/waive"));
    let tx = &mut change.tx;
    hold(tx, &caller, "billing.write", id).await?;
    let open = held(tx, id, part).await?;
    let actor = caller.actor();
    sqlx::query("UPDATE platform.move_part SET waived_why = $2, settled_by = $3, settled_at = now() WHERE id = $1")
        .bind(part)
        .bind(&why)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let what = json!({ "part": part, "reason": why, "amount_minor": open.amount_minor, "currency": open.currency, "membership_id": open.membership_id });
    noted(tx, &actor, "move.part_waived", id, open.person_id, None, Some(what)).await?;
    let now: OpenPart = sqlx::query_as(crate::db::fixed(format!("{PARTS} AND x.id = $2"))).bind(id).bind(part).fetch_one(&mut **tx).await?;
    let answer = Answer::new(StatusCode::OK, 1, &now)?;
    change.finish(&app, answer).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(who: &str, share_ppm: Option<i32>, fixed_minor: Option<i64>, days: (Option<&str>, Option<&str>)) -> Held {
        let day = |d: Option<&str>| d.map(|d| d.parse().unwrap());
        Held {
            membership_id: Uuid::nil(),
            plan: "Solo".into(),
            payer: Uuid::nil(),
            person_id: None,
            old_id: None,
            name: who.into(),
            own: who == "own",
            company_share: false,
            rest: share_ppm.is_none() && fixed_minor.is_none(),
            made_at: None,
            split_id: None,
            share_ppm,
            fixed_minor,
            whole: 8_000,
            currency: "USD".into(),
            starts_on: day(days.0),
            ends_on: day(days.1),
            today: "2026-06-15".parse().unwrap(),
        }
    }

    fn sum(rows: &[Held]) -> Vec<i64> {
        sums(rows, "2026-06-15".parse().unwrap())
    }

    #[test]
    fn the_parts_come_to_the_whole_whoever_has_the_rest() {
        let always = (Some("2020-01-01"), None);
        assert_eq!(
            sum(&[held("own", None, None, (None, None)), held("cy", Some(330_000), None, always), held("foods", None, Some(1_333), always)]),
            [4_027, 2_640, 1_333]
        );
        assert_eq!(sum(&[held("own", None, Some(2_000), (None, None)), held("cy", None, None, always)]), [2_000, 6_000]);
        assert_eq!(sum(&[held("own", None, Some(2_000), (None, None)), held("cy", None, Some(1_000), always)]), [7_000, 1_000]);
        assert_eq!(sum(&[held("own", None, None, (None, None)), held("cy", None, Some(9_000), always)]), [0, 8_000]);
    }

    #[test]
    fn a_part_that_begins_later_or_has_ended_is_worked_out_for_its_own_day() {
        let rows = [
            held("own", None, Some(2_000), (None, None)),
            held("own", None, Some(2_500), (Some("2026-07-01"), None)),
            held("cy", None, None, (Some("2026-07-01"), None)),
            held("ada", None, Some(500), (Some("2020-01-01"), Some("2026-06-10"))),
        ];
        assert_eq!(sum(&rows), [8_000, 2_500, 5_500, 500]);
    }
}
