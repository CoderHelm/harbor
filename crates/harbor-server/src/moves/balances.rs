//! Balances an import could not bring: who, how much, and what a person decided about each.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use harbor_core::money;
use harbor_core::shares::Owing;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgConnection};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{MoveRow, alone, changing_hands, no_load};
use crate::app::App;
use crate::auth::Caller;
use crate::change::{Answer, audit, begin_change};
use crate::error::{Error, Problem, Result, Sent};
use crate::imports;

/// A refused row of balances.csv, with where it was sent and what is wrong with it.
pub(crate) struct Lost {
    pub it: Owing,
    pub file: String,
    pub line: u64,
    pub cause: String,
    pub why: String,
}

/// Keeps what an import could not bring. `here` are the rows it did bring, and `all` is whether it had every balance there is. One that was decided stays so as long as it says the same.
/// Where a person confirmed that Harbor charges, nothing waits for the other system's balances any more. Those come back by their place in `lost`.
pub(crate) async fn keep(db: &mut PgConnection, batch: Uuid, source: &str, all: bool, lost: &[Lost], here: &[&str]) -> Result<Vec<usize>> {
    let mut times: HashMap<Vec<u8>, usize> = HashMap::new();
    let (mut rows, mut keys) = (Vec::new(), Vec::new());
    for l in lost {
        let it = &l.it;
        let payer = it.payer.as_ref().map(|p| (&p.file, &p.key));
        // One that says nothing at all is told apart by its place.
        let place = (it.id.is_empty() && payer.is_none()).then_some((&l.file, l.line));
        let says = serde_json::to_vec(&json!([it.id, payer, it.club, it.currency, it.amount, place])).map_err(|e| Error::Broken(e.into()))?;
        let n = times.entry(says.clone()).or_default();
        *n += 1;
        let key = hex::encode(&Sha256::digest([says.as_slice(), n.to_string().as_bytes()].concat())[..12]);
        keys.push(key.clone());
        rows.push(json!({
            "key": key, "old_id": it.id, "payer_file": payer.map(|p| p.0), "payer_key": payer.map(|p| p.1), "club_key": it.club, "currency": it.currency,
            "amount_text": it.amount, "amount_minor": it.amount_minor, "file": l.file, "line": l.line, "cause": l.cause, "why": l.why,
        }));
    }
    let kept: Vec<String> = sqlx::query_scalar(
        "INSERT INTO platform.balance_out AS b (id, source, key, batch_id, old_id, payer_file, payer_key, club_key, currency, amount_text, amount_minor, file, line, cause, why)
         SELECT gen_random_uuid(), $1, r.key, $2, r.old_id, r.payer_file, r.payer_key, r.club_key, r.currency, r.amount_text, r.amount_minor, r.file, r.line, r.cause, r.why
         FROM jsonb_to_recordset($3) r(key text, old_id text, payer_file text, payer_key text, club_key text, currency text, amount_text text, amount_minor bigint, file text, line bigint, cause text, why text)
         LEFT JOIN platform.import_record c ON c.source = $1 AND c.file = 'clubs' AND c.source_key = r.club_key
         LEFT JOIN platform.import_record p ON p.source = $1 AND p.file = 'people' AND r.payer_file = 'people' AND p.source_key = r.payer_key
         WHERE NOT (platform.harbor_began(c.target_id, p.target_id) AND (platform.runner(c.target_id, 'payments', p.target_id) IS NOT NULL OR billing.charged_here(c.target_id, $2)))
         ON CONFLICT (source, key) DO UPDATE SET batch_id = excluded.batch_id, file = excluded.file, line = excluded.line, cause = excluded.cause, why = excluded.why, gone_at = NULL
         RETURNING b.key",
    )
    .bind(source)
    .bind(batch)
    .bind(Value::Array(rows))
    .fetch_all(&mut *db)
    .await?;
    sqlx::query("UPDATE platform.balance_out SET gone_at = now() WHERE source = $1 AND gone_at IS NULL AND batch_id <> $2 AND ($3 OR old_id = ANY($4))")
        .bind(source)
        .bind(batch)
        .bind(all)
        .bind(here)
        .execute(&mut *db)
        .await?;
    sqlx::query("UPDATE platform.import_batch SET balances_kept = true WHERE id = $1").bind(batch).execute(db).await?;
    let kept: HashSet<String> = kept.into_iter().collect();
    Ok(keys.iter().enumerate().filter(|(_, key)| !kept.contains(*key)).map(|(n, _)| n).collect())
}

/// What a person has to know about each balance that did not come in and that nothing waits for, and the same without the name.
pub(crate) async fn told(db: &mut PgConnection, source: &str, lost: &[&Lost]) -> Result<Vec<(String, &'static str)>> {
    let of = |n: usize| lost.iter().map(|l| l.it.payer.as_ref().map(|p| if n == 0 { p.file.clone() } else { p.key.clone() })).collect::<Vec<_>>();
    let names: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT coalesce(p.first_name || ' ' || p.last_name, c.name, 'Number ' || nullif(l.key, ''))
         FROM unnest($2::text[], $3::text[]) WITH ORDINALITY l(file, key, place) LEFT JOIN platform.import_record r ON r.source = $1 AND r.file = l.file AND r.source_key = l.key
           LEFT JOIN people.person p ON l.file = 'people' AND p.id = r.target_id LEFT JOIN people.company c ON l.file = 'companies' AND c.id = r.target_id ORDER BY l.place",
    )
    .bind(source)
    .bind(of(0))
    .bind(of(1))
    .fetch_all(db)
    .await?;
    let text = |(l, name): (&&Lost, Option<String>)| {
        let name = name.unwrap_or_else(|| "Somebody the row does not name".into());
        let (currency, here) = (&l.it.currency, "Harbor charges them already, so nothing waits for this.");
        match l.it.amount_minor {
            Some(n) if n > 0 => {
                let owed = money::format(n, currency);
                let text = format!("{name}: {owed} {currency} owed did not come in. {here} If it is still owed, bill it in Harbor.");
                (text, "What this payer owes did not come in. Harbor charges them already, so nothing waits for this.")
            }
            Some(n) => {
                let credit = money::format(-n, currency);
                let text =
                    format!("{name}: {credit} {currency} in credit did not come in. {here} Give it to them in Harbor as a credit, or they pay too much.");
                (text, "What this payer has in credit did not come in. Harbor charges them already, so nothing waits for this.")
            }
            None => {
                let text = format!(
                    "{name}: the balance \"{}\" cannot be read, and it may be credit. {here} Look it up in your current system. If it is credit, give it to them in Harbor.",
                    l.it.amount
                );
                (text, "The balance of this payer cannot be read, and it may be credit. Harbor charges them already, so nothing waits for this.")
            }
        }
    };
    Ok(lost.iter().zip(names).map(text).collect())
}

/// A balance that did not come in.
#[derive(Debug, Clone, Serialize, FromRow, ToSchema)]
pub struct BalanceOut {
    pub id: Uuid,
    /// The number of the row in the current system. Empty when it has none.
    pub old_id: String,
    /// Whoever the row names, by name when Harbor has them. Empty for a key.
    pub payer: String,
    pub person_id: Option<Uuid>,
    pub company_id: Option<Uuid>,
    /// Nothing when it cannot be told.
    pub club_id: Option<Uuid>,
    pub club: Option<String>,
    /// As the row says it. Empty when it does not.
    pub currency: String,
    /// The amount as it is in the file.
    pub amount_text: String,
    /// Below zero is credit. Nothing when it cannot be read.
    pub amount_minor: Option<i64>,
    /// What Harbor has as the opening balance of this payer there.
    pub harbor_minor: Option<i64>,
    /// In what Harbor bills at that club.
    pub club_currency: Option<String>,
    pub file: String,
    pub line: i64,
    /// What several have in common.
    pub cause: String,
    pub why: String,
    /// `again` when it is to be loaded again corrected, `by_hand` when somebody entered it, and `left_out`.
    pub decision: Option<String>,
    pub entered_minor: Option<i64>,
    pub reason: Option<String>,
    pub decided_by: Option<String>,
    /// It holds the switch, and nobody charges its payer when it may be credit.
    pub open: bool,
}

impl BalanceOut {
    /// For a key. The row can say anything, so only what Harbor could read of it is left.
    fn without_names(mut self) -> Self {
        self.payer.clear();
        self.why.clone_from(&self.cause);
        if self.amount_minor.is_none() {
            self.amount_text.clear();
        }
        self
    }
}

const LIST: &str = "SELECT w.id, w.old_id, coalesce(p.first_name || ' ' || p.last_name, co.name, 'Number ' || nullif(w.payer_key, ''), 'Nobody it names') AS payer, w.person_id, w.company_id,
       w.club_id, c.name AS club, w.currency, w.amount_text, w.amount_minor, w.harbor_minor, c.currency::text AS club_currency, w.file, w.line, w.cause, w.why, w.decision, w.entered_minor, w.reason,
       w.actor ->> 'name' AS decided_by, w.open
     FROM platform.balance_waits w LEFT JOIN people.person p ON p.id = w.person_id LEFT JOIN people.company co ON co.id = w.company_id LEFT JOIN platform.club c ON c.id = w.club_id";

/// All of the system an import is from, whichever import had them last: what waits must not be out of sight.
async fn of_import(db: &mut PgConnection, id: Uuid) -> Result<Vec<BalanceOut>> {
    let sql = format!(
        "{LIST} WHERE w.source = (SELECT source FROM platform.import_batch WHERE id = $1 AND state = 'done') ORDER BY NOT w.open, w.cause, w.file, w.line, w.id"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(id).fetch_all(db).await?)
}

/// Those of a club that still wait, or of these people there. One whose club or payer cannot be told could be any, and
/// whoever pays at two clubs is asked about at both.
pub(super) async fn open(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Vec<BalanceOut>> {
    let (Some(club), Some(source)) = (about.club_id, about.source.as_deref()) else { return Ok(Vec::new()) };
    let sql = format!(
        "{LIST} WHERE w.source = $1 AND w.open AND (w.club_id = $2 OR w.club_id IS NULL OR w.id IN (SELECT b.id FROM platform.balance_out b JOIN platform.import_problem p
             ON p.batch_id = b.batch_id AND p.severity = 'refused' AND coalesce(p.their_file, p.file) = b.file AND coalesce(p.their_line, p.line) = b.line
             WHERE b.source = $1 AND b.gone_at IS NULL AND coalesce($2 = ANY(platform.clubs_of($1, p.club_keys)), true)))
         AND ($3::uuid[] IS NULL OR w.person_id = ANY($3) OR coalesce(w.person_id, w.company_id) IS NULL)
         ORDER BY w.cause, w.file, w.line, w.id"
    );
    Ok(sqlx::query_as(crate::db::fixed(sql)).bind(source).bind(club).bind(people).fetch_all(db).await?)
}

/// How many a refusal names.
const NAMED: usize = 3;

/// What stands in the way as long as a balance waits. Nothing when none does.
pub(super) async fn waits(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<Option<String>> {
    let kept: Option<bool> = sqlx::query_scalar(
        "SELECT balances_kept FROM platform.import_batch WHERE source = $1 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1",
    )
    .bind(&about.source)
    .fetch_optional(&mut *db)
    .await?;
    if kept == Some(false) {
        return Ok(Some(
            "The last import is from before Harbor kept a list of balances that did not come in. Load all files of your current system again.".into(),
        ));
    }
    let open = open(db, about, people).await?;
    if open.is_empty() {
        return Ok(None);
    }
    let one = |b: &BalanceOut| {
        let what = match b.amount_minor {
            Some(n) if n < 0 => format!("{} {} in credit", money::format(-n, &b.currency), b.currency),
            Some(n) => format!("{} {} owed", money::format(n, &b.currency), b.currency),
            None => "an amount that cannot be read".into(),
        };
        let waits = if b.decision.as_deref() == Some("again") { ", which is to be loaded again" } else { "" };
        format!("{}: {what}, {} line {}{waits}.", b.payer, b.file, b.line)
    };
    let shown: Vec<String> = open.iter().take(NAMED).map(one).collect();
    let more = if open.len() > NAMED { format!(" And {} more.", open.len() - NAMED) } else { String::new() };
    let head = if open.len() == 1 { "One balance did".into() } else { format!("{} balances did", open.len()) };
    Ok(Some(format!("{head} not come in. {}{more} Load them again corrected, or open the last import and decide about each.", shown.join(" "))))
}

/// The import to open to say what becomes of each. Nothing when all files have to be loaded again first.
pub(super) async fn where_to_decide(db: &mut PgConnection, source: Option<&str>) -> Result<Option<Uuid>> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM (SELECT id, balances_kept FROM platform.import_batch WHERE source = $1 AND state = 'done' AND whole ORDER BY finished_at DESC, id DESC LIMIT 1) b
         WHERE balances_kept",
    )
    .bind(source)
    .fetch_optional(db)
    .await?)
}

/// Refuses as long as a balance waits.
pub(super) async fn settled(db: &mut PgConnection, about: &MoveRow, people: Option<&[Uuid]>) -> Result<()> {
    waits(db, about, people).await?.map_or(Ok(()), |why| Err(Error::conflict(why)))
}

/// The balances that did not come in from the system of this import, and what was decided about each. One that a later import had right is not among them.
#[utoipa::path(get, path = "/v1/imports/{id}/balances", operation_id = "listBalancesOut", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = [BalanceOut])))]
pub async fn list(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<BalanceOut>>> {
    caller.need("imports.run")?;
    let all = of_import(&mut *app.pool.acquire().await?, id).await?;
    Ok(Json(if caller.is_key() { all.into_iter().map(BalanceOut::without_names).collect() } else { all }))
}

#[derive(Serialize, Deserialize, ToSchema)]
pub struct DecideBalance {
    /// `again`: it is corrected in the current system and loaded again. The switch waits for that. `by_hand`: enter it now.
    /// `left_out`: nobody is asked for it, and nobody gets it as credit.
    pub decision: String,
    /// Only with `by_hand`: all this payer owes at this club. Below zero is credit. It takes the place of an opening balance Harbor has.
    #[serde(default)]
    pub amount_minor: Option<i64>,
    pub reason: String,
}

/// Decide what becomes of a balance that did not come in. It is kept with your name and the reason. A key cannot decide it.
#[utoipa::path(post, path = "/v1/imports/{id}/balances/{balance}", operation_id = "decideBalanceOut", tag = "Moving data", params(("id" = Uuid, Path), ("balance" = Uuid, Path)), request_body = DecideBalance,
    responses((status = 200, body = [BalanceOut]), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub async fn decide(
    State(app): State<App>,
    caller: Caller,
    Path((id, balance)): Path<(Uuid, Uuid)>,
    headers: HeaderMap,
    body: Sent<DecideBalance>,
) -> Result<Answer> {
    for permission in caller.bills_a_club() {
        caller.need(permission)?;
    }
    caller.proved_person()?;
    let Json(body) = body?;
    let reason = body.reason.trim().to_string();
    if reason.chars().count() < 3 || reason.chars().count() > 1_000 {
        return Err(Error::invalid("reason", "Say why, in a few words."));
    }
    let action = match body.decision.as_str() {
        "again" => "import.balance_to_correct",
        "by_hand" => "import.balance_entered",
        "left_out" => "import.balance_left_out",
        _ => return Err(Error::invalid("decision", "Say again, by_hand or left_out.")),
    };
    let entered = match (body.decision.as_str(), body.amount_minor) {
        ("by_hand", Some(n)) if n != 0 && n.unsigned_abs() <= MOST => Some(n),
        ("by_hand", _) => return Err(Error::invalid("amount_minor", "Say what they owe, or what credit they have.")),
        (_, Some(_)) => return Err(Error::invalid("amount_minor", "An amount belongs only to a balance that is entered by hand.")),
        _ => None,
    };
    let mut change = begin_change!(app, caller, headers, body, &format!("POST /v1/imports/{id}/balances/{balance}"));
    let tx = &mut change.tx;
    alone(tx, false).await?;
    let source: Option<String> = sqlx::query_scalar("SELECT source FROM platform.balance_out WHERE id = $1 AND gone_at IS NULL AND source = (SELECT source FROM platform.import_batch WHERE id = $2) FOR UPDATE")
        .bind(balance)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
    let source = source.ok_or_else(|| Error::not_found("balance"))?;
    no_load(tx, &source).await?;
    let sql = format!("{LIST} WHERE w.id = $1");
    let was: BalanceOut = sqlx::query_as(crate::db::fixed(sql)).bind(balance).fetch_one(&mut **tx).await?;
    if was.decision.as_deref() == Some("by_hand") && !was.open && entered.is_none() {
        return Err(Error::conflict("This balance was entered in Harbor already. Correct it there."));
    }
    let actor = caller.actor();
    if let Some(amount) = entered {
        let (Some(club), Some(currency), true) = (was.club_id, was.club_currency.as_deref(), was.person_id.or(was.company_id).is_some()) else {
            return Err(Error::conflict(
                "Harbor does not have this payer or this club, so there is nobody to enter it for. Load the files again corrected, or leave it out.",
            ));
        };
        if !was.currency.is_empty() && was.currency != currency {
            return Err(Error::conflict(format!(
                "This row is in {}, and the club bills in {currency}. Load it again corrected, or leave it out.",
                was.currency
            )));
        }
        changing_hands(tx).await?;
        imports::enter_balance(
            tx,
            imports::ByHand { club, person: was.person_id, company: was.company_id, currency, amount, actor: &actor },
            (&source, id, &was.old_id),
        )
        .await?;
    }
    sqlx::query("UPDATE platform.balance_out SET decision = $2, entered_minor = $3, reason = $4, actor = $5, decided_at = now() WHERE id = $1")
        .bind(balance)
        .bind(&body.decision)
        .bind(entered)
        .bind(&reason)
        .bind(&actor)
        .execute(&mut **tx)
        .await?;
    let before = json!({ "decision": was.decision, "amount_minor": was.harbor_minor });
    let after = json!({
        "reason": reason, "club_id": was.club_id, "amount_minor": entered.or(was.amount_minor), "currency": if entered.is_some() { was.club_currency.as_deref() } else { Some(was.currency.as_str()) },
        "in_the_file": was.amount_text, "old_id": was.old_id, "with_id": was.company_id, "balance_id": balance,
    });
    audit(tx, &actor, action, ("import", id), was.person_id, Some(before), Some(after)).await?;
    let answer = Answer::unversioned(StatusCode::OK, &of_import(tx, id).await?)?;
    change.finish(&app, answer).await
}

/// The most that can be entered, in the smallest unit.
const MOST: u64 = 100_000_000_000;
