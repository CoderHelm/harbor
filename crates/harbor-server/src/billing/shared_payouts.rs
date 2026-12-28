//! Payouts of a provider account that several clubs use under one key. Each club gets the part whose payments are its own, as a
//! payout of its own. A line that fits no club goes into nobody's books until its payment is known, or until somebody who may
//! bill at every one of these clubs says where it belongs.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::invoices::{hold, reason};
use super::ledger::{Post, post};
use super::matching::{Named, NotKnown, Placed, REST, hold_at_once, look_once_more, part, place, place_later};
use super::provider::{Payout as Sent, PayoutLine as SentLine};
use super::{harbor, payments, settings, stops};
use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::change::{Answer, audit, begin_change, event};
use crate::db::one_moment;
use crate::error::{Error, Problem, Result, Sent as Body};

/// What makes accounts one place at the provider, for a row `x`, held against the account `v`.
const SAME: &str = "x.provider = v.provider AND x.key_name = v.key_name AND x.merchant_account IS NOT DISTINCT FROM v.settings ->> 'merchant_account'";

const BY_CHOICE: &str = "Such fees go to this club";
const FOUND: &str = "Found later";

/// Books a payout in parts, one for each club that has something in it. The place must be locked, and the payers held.
pub(super) async fn split(tx: &mut PgConnection, account: Uuid, same: &[Uuid], p: &Sent, lines: Vec<(SentLine, Placed)>, new: &mut NotKnown) -> Result<()> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO billing.shared_payout (id, provider, key_name, merchant_account, provider_ref, accounts, arrived_on, net_minor, currency)
         SELECT $1, v.provider, v.key_name, v.settings ->> 'merchant_account', $3, $4, $5, $6, $7 FROM billing.provider_account v WHERE v.id = $2",
    )
    .bind(id)
    .bind(account)
    .bind(&p.provider_ref)
    .bind(same)
    .bind(p.arrived_on)
    .bind(p.net_minor)
    .bind(&p.currency)
    .execute(&mut *tx)
    .await?;
    let chosen: HashMap<String, Uuid> = sqlx::query_as::<_, (String, Uuid)>(crate::db::fixed(format!(
        "SELECT x.what, x.provider_account_id FROM billing.shared_fee x JOIN billing.provider_account v ON v.id = $1 WHERE x.ended_at IS NULL AND x.provider_account_id = ANY($2) AND {SAME}"
    )))
    .bind(account)
    .bind(same)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .collect();
    let (mut parts, mut noted) = (BTreeMap::<Uuid, Vec<(SentLine, Placed)>>::new(), Vec::new());
    for (l, placed) in lines {
        let by_choice = if alone(&l.kind, l.payment_ref.as_deref()) { l.what.as_ref().and_then(|w| chosen.get(w)).copied() } else { None };
        let to = placed.account.or(by_choice);
        if placed.account.is_none() {
            noted.push((l.clone(), to));
        }
        if let Some(to) = to {
            parts.entry(to).or_default().push((l, placed));
        }
    }
    keep(tx, id, noted, new).await?;
    for (account, lines) in parts {
        let net = lines.iter().map(|(l, _)| l.gross_minor - l.fee_minor).sum();
        new.lines.extend(part(tx, account, p, net, lines, Some(id)).await?);
    }
    Ok(())
}

/// Keeps the lines that nothing here is known of, each with the account that somebody chose for such fees.
async fn keep(tx: &mut PgConnection, payout: Uuid, lines: Vec<(SentLine, Option<Uuid>)>, new: &mut NotKnown) -> Result<()> {
    let ids: Vec<Uuid> = lines.iter().map(|_| Uuid::now_v7()).collect();
    let waits = |(l, to): &(SentLine, Option<Uuid>)| to.is_none() && (l.provider_ref.is_some() || l.payment_ref.is_some());
    new.shared.extend(ids.iter().zip(&lines).filter(|(_, line)| waits(line)).map(|(id, _)| *id));
    sqlx::query(
        "INSERT INTO billing.shared_line (id, shared_payout_id, line_ref, kind, what, provider_ref, payment_ref, gross_minor, fee_minor, provider_account_id, placed_at, placed_by, placed_note)
         SELECT x.id, $1, x.line_ref, x.kind, x.what, x.provider_ref, x.payment_ref, x.gross, x.fee, x.account, CASE WHEN x.account IS NOT NULL THEN now() END,
           CASE WHEN x.account IS NOT NULL THEN $11::jsonb END, CASE WHEN x.account IS NOT NULL THEN $12 END
         FROM UNNEST($2::uuid[], $3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::bigint[], $9::bigint[], $10::uuid[]) x (id, line_ref, kind, what, provider_ref, payment_ref, gross, fee, account)",
    )
    .bind(payout)
    .bind(ids)
    .bind(lines.iter().map(|(l, _)| &l.line_ref).collect::<Vec<_>>())
    .bind(lines.iter().map(|(l, _)| &l.kind).collect::<Vec<_>>())
    .bind(lines.iter().map(|(l, _)| &l.what).collect::<Vec<_>>())
    .bind(lines.iter().map(|(l, _)| &l.provider_ref).collect::<Vec<_>>())
    .bind(lines.iter().map(|(l, _)| &l.payment_ref).collect::<Vec<_>>())
    .bind(lines.iter().map(|(l, _)| l.gross_minor).collect::<Vec<_>>())
    .bind(lines.iter().map(|(l, _)| l.fee_minor).collect::<Vec<_>>())
    .bind(lines.iter().map(|(_, to)| *to).collect::<Vec<_>>())
    .bind(harbor())
    .bind(BY_CHOICE)
    .execute(tx)
    .await?;
    Ok(())
}

/// A fee that names no payment, so nothing says whose it is.
fn alone(kind: &str, payment_ref: Option<&str>) -> bool {
    kind == "fee" && payment_ref.is_none()
}

#[derive(FromRow)]
struct Line {
    id: Uuid,
    line_ref: String,
    kind: String,
    what: Option<String>,
    provider_ref: Option<String>,
    payment_ref: Option<String>,
    gross_minor: i64,
    fee_minor: i64,
    shared_payout_id: Uuid,
    payout_ref: String,
    accounts: Vec<Uuid>,
    arrived_on: NaiveDate,
    currency: String,
}

impl Line {
    fn sent(&self) -> SentLine {
        SentLine {
            line_ref: self.line_ref.clone(),
            kind: self.kind.clone(),
            what: self.what.clone(),
            provider_ref: self.provider_ref.clone(),
            payment_ref: self.payment_ref.clone(),
            gross_minor: self.gross_minor,
            fee_minor: self.fee_minor,
        }
    }
}

const WAITING: &str = "SELECT l.id, l.line_ref, l.kind, l.what, l.provider_ref, l.payment_ref, l.gross_minor, l.fee_minor, l.shared_payout_id, s.provider_ref AS payout_ref, s.accounts, s.arrived_on, s.currency::text AS currency
   FROM billing.shared_line l JOIN billing.shared_payout s ON s.id = l.shared_payout_id WHERE l.provider_account_id IS NULL";

/// Puts a line that waited into the books of one club: its part of the payout grows by it, or begins with it. The payers of the
/// line must be held. Gives back the new line in these books, or nothing when somebody did so before.
async fn give(tx: &mut PgConnection, line: Uuid, account: Uuid, by: &Value, note: &str) -> Result<Option<Uuid>> {
    let row: Option<Line> = sqlx::query_as(crate::db::fixed(format!("{WAITING} AND l.id = $1 FOR UPDATE OF l"))).bind(line).fetch_optional(&mut *tx).await?;
    let Some(l) = row else { return Ok(None) };
    let provider = payments::provider_account(tx, account).await?;
    let club = settings::club(tx, provider.club_id).await?;
    sqlx::query("UPDATE billing.shared_line SET provider_account_id = $2, placed_at = now(), placed_by = $3, placed_note = $4 WHERE id = $1")
        .bind(line)
        .bind(account)
        .bind(by)
        .bind(note)
        .execute(&mut *tx)
        .await?;
    let net = l.gross_minor - l.fee_minor;
    let (payout, first): (Uuid, bool) = sqlx::query_as(
        "INSERT INTO billing.payout AS p (id, provider_account_id, provider_ref, arrived_on, net_minor, currency, shared_payout_id) VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (provider_account_id, provider_ref) DO UPDATE SET net_minor = p.net_minor + excluded.net_minor RETURNING p.id, p.id = $1",
    )
    .bind(Uuid::now_v7())
    .bind(account)
    .bind(&l.payout_ref)
    .bind(l.arrived_on)
    .bind(net)
    .bind(&l.currency)
    .bind(l.shared_payout_id)
    .fetch_one(&mut *tx)
    .await?;
    let is_fee = l.kind == "fee";
    let problem = if is_fee {
        None
    } else if l.line_ref == REST {
        Some("sum")
    } else {
        Some("unknown")
    };
    let id = Uuid::now_v7();
    let held = if is_fee { 0 } else { l.gross_minor };
    sqlx::query(
        "INSERT INTO billing.payout_line (id, payout_id, line_ref, kind, provider_ref, payment_ref, gross_minor, fee_minor, problem, unmatched_minor) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(id)
    .bind(payout)
    .bind(&l.line_ref)
    .bind(&l.kind)
    .bind(&l.provider_ref)
    .bind(&l.payment_ref)
    .bind(l.gross_minor)
    .bind(l.fee_minor)
    .bind(problem)
    .bind(held)
    .execute(&mut *tx)
    .await?;
    let actor = harbor();
    let p = Post {
        club: club.id,
        kind: "payout_line_given",
        source: id,
        on: club.today,
        currency: &l.currency,
        memo: "Payout from the payment provider",
        actor: by,
    };
    post(tx, p, &[("bank", None, net), ("fees", None, held - net), ("unmatched", None, -held)]).await?;
    if first {
        event(tx, &actor, "payout.arrived", ("payout", payout), 1, json!({})).await?;
    }
    stops::here().await;
    // What it is about may be known by now, and then it has its place at once.
    place_later(tx, &club, id).await?;
    Ok(Some(id))
}

/// Gives the lines that waited for this payment, refund or dispute to the club it belongs to. Its payer must be held.
pub(super) async fn learned(tx: &mut PgConnection, account: Uuid, provider_ref: &str) -> Result<()> {
    let lines: Vec<Uuid> = sqlx::query_scalar(
        "SELECT l.id FROM billing.shared_line l JOIN billing.shared_payout s ON s.id = l.shared_payout_id
         WHERE l.provider_account_id IS NULL AND $1 = ANY(s.accounts) AND (l.provider_ref = $2 OR l.payment_ref = $2) ORDER BY s.id, l.id",
    )
    .bind(account)
    .bind(provider_ref)
    .fetch_all(&mut *tx)
    .await?;
    for line in lines {
        give(tx, line, account, &harbor(), FOUND).await?;
    }
    Ok(())
}

/// Looks once more at the lines that wait where this club has a part. Each on its own, so that nobody holds one payer while waiting
/// for another.
pub(super) async fn look_again(app: &App, club: Uuid) -> Result<()> {
    let lines: Vec<Uuid> = sqlx::query_scalar(
        "SELECT l.id FROM billing.shared_line l JOIN billing.shared_payout s ON s.id = l.shared_payout_id
         WHERE l.provider_account_id IS NULL AND (l.provider_ref IS NOT NULL OR l.payment_ref IS NOT NULL)
           AND s.accounts && ARRAY(SELECT id FROM billing.provider_account WHERE club_id = $1) ORDER BY s.id, l.id",
    )
    .bind(club)
    .fetch_all(&app.pool)
    .await?;
    for line in lines {
        let mut tx = app.pool.begin().await?;
        if let Some(l) = waiting(&mut tx, line).await?
            && let Some(account) = place(&mut tx, &l.accounts, &[l.sent()], None).await?.pop().and_then(|p| p.account)
        {
            hold_payers(&mut tx, &l, account).await?;
            give(&mut tx, line, account, &harbor(), FOUND).await?;
            payments::stop_what_is_wrong(app, &mut tx, None).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}

async fn waiting(db: &mut PgConnection, line: Uuid) -> Result<Option<Line>> {
    Ok(sqlx::query_as(crate::db::fixed(format!("{WAITING} AND l.id = $1"))).bind(line).fetch_optional(db).await?)
}

async fn payers(tx: &mut PgConnection, l: &Line, account: Uuid) -> Result<Vec<Uuid>> {
    let mut named = Named::default();
    named.add_later(&l.kind, l.provider_ref.as_deref(), l.payment_ref.as_deref());
    named.payers(tx, account).await
}

async fn hold_payers(tx: &mut PgConnection, l: &Line, account: Uuid) -> Result<()> {
    for payer in payers(tx, l, account).await? {
        hold(tx, payer).await?;
    }
    Ok(())
}

/// Which of these lines name something that is known by now, and through which of the accounts it went.
pub(super) async fn known_now(tx: &mut PgConnection, same: &[Uuid], lines: &[Uuid]) -> Result<Vec<(Uuid, Uuid)>> {
    if lines.is_empty() {
        return Ok(vec![]);
    }
    let rows: Vec<Line> = sqlx::query_as(crate::db::fixed(format!("{WAITING} AND l.id = ANY($1) ORDER BY l.id"))).bind(lines).fetch_all(&mut *tx).await?;
    let sent: Vec<SentLine> = rows.iter().map(Line::sent).collect();
    let placed = place(tx, same, &sent, None).await?;
    Ok(rows.iter().zip(placed).filter_map(|(l, p)| Some((l.id, p.account?))).collect())
}

/// Gives a line to the club of this account, if its payers can be held without waiting.
pub(super) async fn give_at_once(tx: &mut PgConnection, line: Uuid, account: Uuid) -> Result<()> {
    if let Some(l) = waiting(tx, line).await? {
        let payers = payers(tx, &l, account).await?;
        hold_at_once(tx, payers).await?;
        give(tx, line, account, &harbor(), FOUND).await?;
    }
    Ok(())
}

/// The clubs where somebody may bill, or all.
fn reach(caller: &Caller) -> Result<Option<Vec<Uuid>>> {
    let mut clubs = None;
    for permission in caller.bills_a_club() {
        clubs = overlap(clubs, caller.clubs(permission)?);
    }
    Ok(clubs)
}

/// Whoever may bill at only some of the clubs gets the answer for something that is not there.
async fn need_all(db: &mut PgConnection, caller: &Caller, accounts: &[Uuid], what: &str) -> Result<()> {
    let clubs: Vec<Uuid> =
        sqlx::query_scalar("SELECT DISTINCT club_id FROM billing.provider_account WHERE id = ANY($1) ORDER BY 1").bind(accounts).fetch_all(db).await?;
    for club in clubs {
        for permission in caller.bills_a_club() {
            caller.need_of(permission, club, what)?;
        }
    }
    Ok(())
}

/// A payout as it stands at the bank, with what each club got of it.
#[derive(Serialize, FromRow, ToSchema)]
pub struct SharedPayout {
    pub id: Uuid,
    pub provider: String,
    pub provider_ref: String,
    pub arrived_on: NaiveDate,
    pub net_minor: i64,
    pub currency: String,
    /// How many lines are in no club's books yet, and what they come to.
    pub waiting: i64,
    pub waiting_minor: i64,
    /// The clubs that share the account, which are the ones a line can belong to.
    pub club_ids: Vec<Uuid>,
    #[sqlx(skip)]
    pub parts: Vec<SharedPart>,
    /// The first 50 lines that wait.
    #[sqlx(skip)]
    pub lines: Vec<SharedLine>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct SharedPart {
    #[serde(skip)]
    pub shared_payout_id: Uuid,
    pub payout_id: Uuid,
    pub club_id: Uuid,
    pub club: String,
    pub net_minor: i64,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct SharedLine {
    pub id: Uuid,
    #[serde(skip)]
    pub shared_payout_id: Uuid,
    /// `payment`, `refund`, `dispute`, `fee` or `other`.
    pub kind: String,
    /// The provider's own word for a fee.
    pub what: Option<String>,
    pub provider_ref: Option<String>,
    pub gross_minor: i64,
    pub fee_minor: i64,
    /// Whether the choice of a club can count for such fees from now on.
    pub can_repeat: bool,
}

/// Which club a kind of fee goes to from now on.
#[derive(Serialize, FromRow, ToSchema)]
pub struct SharedFee {
    pub id: Uuid,
    pub provider: String,
    pub what: String,
    pub club_id: Uuid,
    pub club: String,
    pub note: String,
    pub made_by: Option<String>,
    pub made_at: DateTime<Utc>,
    /// The clubs that share the account.
    pub club_ids: Vec<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct SharedPayouts {
    /// The latest 60, the ones with something that waits first.
    pub payouts: Vec<SharedPayout>,
    pub fees: Vec<SharedFee>,
}

/// List the payouts of provider accounts that several clubs share. Only for somebody who may bill at every club of the account.
/// Everybody else sees the part of their own club with `readMatching`.
#[utoipa::path(get, path = "/v1/billing/shared-payouts", operation_id = "listSharedPayouts", tag = "Billing", responses((status = 200, body = SharedPayouts)))]
pub async fn list(State(app): State<App>, caller: Caller) -> Result<Json<SharedPayouts>> {
    let clubs = reach(&caller)?;
    let mut tx = one_moment(&app.pool).await?;
    let mut payouts: Vec<SharedPayout> = sqlx::query_as(
        "SELECT s.id, s.provider, s.provider_ref, s.arrived_on, s.net_minor, s.currency::text AS currency, w.waiting, w.waiting_minor, ARRAY(SELECT DISTINCT club_id FROM billing.provider_account WHERE id = ANY(s.accounts) ORDER BY 1) AS club_ids
         FROM billing.shared_payout s CROSS JOIN LATERAL (SELECT count(*) AS waiting, coalesce(sum(gross_minor - fee_minor), 0)::bigint AS waiting_minor
           FROM billing.shared_line WHERE shared_payout_id = s.id AND provider_account_id IS NULL) w
         WHERE $1::uuid[] IS NULL OR NOT EXISTS (SELECT 1 FROM billing.provider_account v WHERE v.id = ANY(s.accounts) AND v.club_id <> ALL($1))
         ORDER BY w.waiting = 0, s.arrived_on DESC, s.id DESC LIMIT 60",
    )
    .bind(&clubs)
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<Uuid> = payouts.iter().map(|p| p.id).collect();
    let parts: Vec<SharedPart> = sqlx::query_as(
        "SELECT p.shared_payout_id, p.id AS payout_id, v.club_id, c.name AS club, p.net_minor FROM billing.payout p JOIN billing.provider_account v ON v.id = p.provider_account_id
           JOIN platform.club c ON c.id = v.club_id WHERE p.shared_payout_id = ANY($1) ORDER BY c.name, p.id",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let lines: Vec<SharedLine> = sqlx::query_as(
        "SELECT id, shared_payout_id, kind, what, provider_ref, gross_minor, fee_minor, kind = 'fee' AND payment_ref IS NULL AND what IS NOT NULL AS can_repeat
         FROM (SELECT id, shared_payout_id, kind, what, provider_ref, payment_ref, gross_minor, fee_minor, row_number() OVER (PARTITION BY shared_payout_id ORDER BY abs(gross_minor) DESC, id) AS n FROM billing.shared_line
           WHERE shared_payout_id = ANY($1) AND provider_account_id IS NULL) x WHERE n <= 50 ORDER BY shared_payout_id, n",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let at: HashMap<Uuid, usize> = ids.iter().enumerate().map(|(n, id)| (*id, n)).collect();
    parts.into_iter().for_each(|p| payouts[at[&p.shared_payout_id]].parts.push(p));
    lines.into_iter().for_each(|l| payouts[at[&l.shared_payout_id]].lines.push(l));
    let fees = sqlx::query_as(crate::db::fixed(format!(
        "SELECT x.id, x.provider, x.what, v.club_id, c.name AS club, x.note, x.made_by ->> 'name' AS made_by, x.made_at,
           ARRAY(SELECT DISTINCT v.club_id FROM billing.provider_account v WHERE {SAME} ORDER BY 1) AS club_ids
         FROM billing.shared_fee x JOIN billing.provider_account v ON v.id = x.provider_account_id JOIN platform.club c ON c.id = v.club_id
         WHERE x.ended_at IS NULL AND ($1::uuid[] IS NULL OR NOT EXISTS (SELECT 1 FROM billing.provider_account v WHERE {SAME} AND v.club_id <> ALL($1))) ORDER BY x.what, x.id"
    )))
    .bind(&clubs)
    .fetch_all(&mut *tx)
    .await?;
    Ok(Json(SharedPayouts { payouts, fees }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct GiveLine {
    pub club_id: Uuid,
    /// How you know that it belongs there.
    pub note: String,
    /// For a fee that names no payment: such fees go to this club from now on. It never counts for any other line.
    #[serde(default)]
    pub from_now_on: bool,
}

/// Which club has it now.
#[derive(Serialize, ToSchema)]
pub struct GivenTo {
    pub id: Uuid,
    pub club_id: Option<Uuid>,
}

/// The club's account at the place these accounts share.
async fn at_club(db: &mut PgConnection, accounts: &[Uuid], club: Uuid) -> Result<Uuid> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM billing.provider_account WHERE id = ANY($1) AND club_id = $2 ORDER BY state = 'on' DESC, id LIMIT 1")
            .bind(accounts)
            .bind(club)
            .fetch_optional(db)
            .await?;
    found.ok_or_else(|| Error::invalid("club_id", "Choose a club that shares this account at the provider."))
}

/// Say which club a line of a shared payout belongs to. It takes the right to bill at every club of the account, and only a person can say it.
#[utoipa::path(post, path = "/v1/billing/shared-lines/{id}/club", operation_id = "giveSharedLine", tag = "Billing", params(("id" = Uuid, Path)), request_body = GiveLine,
    responses((status = 200, body = GivenTo), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn give_to(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Body<GiveLine>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    caller.person()?;
    let Json(body) = body?;
    // A choice for the future is made by somebody who has just proved who they are.
    if body.from_now_on {
        caller.proved_person()?;
    }
    let note = reason(&body.note)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/shared-lines/{id}/club"));
    let tx = &mut change.tx;
    let accounts: Option<Vec<Uuid>> =
        sqlx::query_scalar("SELECT s.accounts FROM billing.shared_line l JOIN billing.shared_payout s ON s.id = l.shared_payout_id WHERE l.id = $1")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?;
    let accounts = accounts.ok_or_else(|| Error::not_found("line"))?;
    need_all(tx, &caller, &accounts, "line").await?;
    let taken = || Error::conflict("This line is in the books of a club already.");
    let l = waiting(tx, id).await?.ok_or_else(taken)?;
    let mut account = at_club(tx, &accounts, body.club_id).await?;
    if body.from_now_on && !(alone(&l.kind, l.payment_ref.as_deref()) && l.what.is_some()) {
        return Err(Error::invalid("from_now_on", "Only a fee that names no payment can go to the same club from now on."));
    }
    // One that names a payment of another club is never put anywhere else.
    if let Some(whose) = place(tx, &accounts, &[l.sent()], None).await?.pop().and_then(|p| p.account)
        && whose != account
    {
        if payments::provider_account(tx, whose).await?.club_id != body.club_id {
            return Err(Error::invalid("club_id", "Harbor knows this payment by now, and it is of another club."));
        }
        account = whose;
    }
    hold_payers(tx, &l, account).await?;
    let actor = caller.actor();
    let line = give(tx, id, account, &actor, note).await?.ok_or_else(taken)?;
    let about = json!({ "club_id": body.club_id, "amount_minor": l.gross_minor - l.fee_minor, "currency": l.currency, "reason": note });
    audit(tx, &actor, "payout_line.given", ("payout_line", id), None, None, Some(about)).await?;
    if let (true, Some(what)) = (body.from_now_on, &l.what) {
        choose(tx, &actor, account, what, note).await?;
    }
    look_once_more(tx, account, NotKnown { lines: vec![line], shared: vec![] }).await?;
    change.stop_what_is_wrong(&app).await?;
    let answer = Answer::new(StatusCode::OK, 1, &GivenTo { id, club_id: Some(body.club_id) })?;
    change.finish(&app, answer).await
}

/// From now on such fees go to the club of this account.
async fn choose(tx: &mut PgConnection, actor: &Value, account: Uuid, what: &str, note: &str) -> Result<()> {
    // Two who choose at once take turns, and so does a payout that arrives meanwhile.
    let same = payments::same_place(tx, account).await?;
    sqlx::query("SELECT 1 FROM billing.provider_account WHERE id = ANY($1) ORDER BY id FOR NO KEY UPDATE").bind(&same).execute(&mut *tx).await?;
    let before: Option<Uuid> = sqlx::query_scalar(crate::db::fixed(format!(
        "UPDATE billing.shared_fee x SET ended_at = now() FROM billing.provider_account v WHERE v.id = $1 AND {SAME} AND x.what = $2 AND x.ended_at IS NULL
         RETURNING (SELECT club_id FROM billing.provider_account WHERE id = x.provider_account_id)"
    )))
    .bind(account)
    .bind(what)
    .fetch_optional(&mut *tx)
    .await?;
    let (id, club): (Uuid, Uuid) = sqlx::query_as(
        "INSERT INTO billing.shared_fee (id, provider, key_name, merchant_account, what, provider_account_id, note, made_by)
         SELECT $2, v.provider, v.key_name, v.settings ->> 'merchant_account', $3, v.id, $4, $5 FROM billing.provider_account v WHERE v.id = $1
         RETURNING id, (SELECT club_id FROM billing.provider_account WHERE id = $1)",
    )
    .bind(account)
    .bind(Uuid::now_v7())
    .bind(what)
    .bind(note)
    .bind(actor)
    .fetch_one(&mut *tx)
    .await?;
    let was = before.map(|club| json!({ "club_id": club }));
    audit(tx, actor, "payout_fees.chosen", ("payout_fees", id), None, was, Some(json!({ "club_id": club, "what": what, "reason": note }))).await
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct ChangeFee {
    /// The club that gets such fees from now on. Without one, somebody is asked for each of them again.
    pub club_id: Option<Uuid>,
    pub note: String,
}

/// Change which club a kind of fee goes to from now on, or end that. What is in the books already stays there.
#[utoipa::path(post, path = "/v1/billing/shared-fees/{id}", operation_id = "changeSharedFee", tag = "Billing", params(("id" = Uuid, Path)), request_body = ChangeFee,
    responses((status = 200, body = GivenTo), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn fee(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>, headers: HeaderMap, body: Body<ChangeFee>) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need_any(&[permission])?;
    }
    caller.person()?;
    let Json(body) = body?;
    if body.club_id.is_some() {
        caller.proved_person()?;
    }
    let note = reason(&body.note)?;
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/billing/shared-fees/{id}"));
    let tx = &mut change.tx;
    let row: Option<(Uuid, Uuid, String, bool)> = sqlx::query_as(
        "SELECT x.provider_account_id, v.club_id, x.what, x.ended_at IS NOT NULL FROM billing.shared_fee x JOIN billing.provider_account v ON v.id = x.provider_account_id WHERE x.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await?;
    let (account, club, what, ended) = row.ok_or_else(|| Error::not_found("choice"))?;
    let same = payments::same_place(tx, account).await?;
    need_all(tx, &caller, &same, "choice").await?;
    if ended {
        return Err(Error::conflict("Somebody has changed this already. Load the list again."));
    }
    let actor = caller.actor();
    if let Some(club) = body.club_id {
        let to = at_club(tx, &same, club).await?;
        choose(tx, &actor, to, &what, note).await?;
    } else {
        let over = sqlx::query("UPDATE billing.shared_fee SET ended_at = now() WHERE id = $1 AND ended_at IS NULL").bind(id).execute(&mut **tx).await?;
        if over.rows_affected() == 0 {
            return Err(Error::conflict("Somebody has changed this already. Load the list again."));
        }
        let was = json!({ "club_id": club });
        audit(tx, &actor, "payout_fees.ended", ("payout_fees", id), None, Some(was), Some(json!({ "what": what, "reason": note }))).await?;
    }
    let answer = Answer::new(StatusCode::OK, 1, &GivenTo { id, club_id: body.club_id })?;
    change.finish(&app, answer).await
}
