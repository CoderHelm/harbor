//! Memberships as staff see them: how each one stands, what is ahead, and everything that was done.

use std::collections::HashSet;

use axum::Json;
use axum::extract::{Path, Query, State};
use chrono::{DateTime, NaiveDate, Utc};
use harbor_core::membership::{Price, What};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{FromRow, PgConnection};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use super::changes::{can_undo, earliest_end, holder, on_no_bill};
use super::effect::{Outlook, outlook};
use super::rules::{FreezeTerms, LeavingTerms, Rules};
use super::store::{self, Record};
use super::words::{Names, describe};
use crate::app::App;
use crate::auth::{Caller, overlap};
use crate::billing::ahead;
use crate::companies::SEEN_BY;
use crate::error::{Error, Problem, Result};
use crate::people;

#[derive(Serialize, ToSchema)]
pub struct HeldBy {
    pub person_id: Uuid,
    pub name: String,
    pub role: String,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct HeldFreeze {
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    pub name: Option<String>,
    pub fee_minor: i64,
    pub note: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct HeldAddon {
    pub id: Uuid,
    pub name: String,
    pub price_minor: i64,
    pub cadence: String,
    pub while_frozen: bool,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct HeldPrice {
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
    /// The whole price while this holds. For a price for a while, with the one under it.
    pub price_minor: i64,
    /// The code of the reason, such as `list_price`.
    pub code: String,
    pub reason: String,
    pub for_a_while: bool,
    pub note: Option<String>,
    pub approved_by: Option<String>,
    /// The published versions it was taken from, the plan's own price first.
    pub versions: Vec<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct HeldShare {
    pub company_id: Uuid,
    pub company: String,
    pub basis_points: u32,
    pub from: NaiveDate,
    pub to: Option<NaiveDate>,
}

#[derive(Clone, Serialize, ToSchema)]
pub struct MembershipEntry {
    pub id: Uuid,
    pub membership_id: Option<Uuid>,
    /// The version to send in `If-Match` to undo it.
    pub version: Option<i32>,
    pub kind: String,
    /// The day it takes or took effect.
    pub on: NaiveDate,
    pub title: String,
    pub text: String,
    pub reason: Option<String>,
    /// The reason that was chosen from the list. Missing when none was recorded.
    pub reason_name: Option<String>,
    /// Who did it. "Harbor" when it happened by itself.
    pub by: String,
    pub at: DateTime<Utc>,
    /// `scheduled`, `done`, `undone`, or `passed_over` when it never got to happen.
    pub state: String,
    /// Why it will not happen, for one that is set aside.
    pub why_not: Option<String>,
    pub undone_by: Option<String>,
    pub can_undo: bool,
    pub waived: bool,
    pub plan: Option<String>,
}

/// One membership, with everything about it that staff act on.
#[derive(Serialize, ToSchema)]
pub struct HeldMembership {
    pub id: Uuid,
    pub version: i32,
    /// Today at its club.
    pub today: NaiveDate,
    pub state: String,
    pub plan_id: Uuid,
    pub plan: String,
    pub cadence: String,
    pub club_id: Uuid,
    pub club: String,
    pub currency: String,
    pub payer_id: Uuid,
    pub payer: String,
    pub holder_id: Option<Uuid>,
    pub starts_on: NaiveDate,
    pub billed_through: Option<NaiveDate>,
    /// Called off or taken back, so nothing is owed for it.
    pub void: bool,
    /// The day whose changes Harbor could not write, while that is so. Until then its lists may show an older price or state, and
    /// nobody is billed for it. Harbor tries again every day, and `catchUpMembership` tries at once.
    pub not_updated_since: Option<NaiveDate>,
    pub price_minor: i64,
    pub covers: u32,
    pub notice_days: u32,
    /// The first last day the terms allow, for someone who asks today.
    pub earliest_end: NaiveDate,
    /// The last day it can be taken back at no cost, while there is one.
    pub cool_off_until: Option<NaiveDate>,
    /// The kinds of freeze the rules offer today.
    pub freeze_kinds: Vec<FreezeTerms>,
    pub leaving: LeavingTerms,
    pub outlook: Outlook,
    pub people: Vec<HeldBy>,
    pub prices: Vec<HeldPrice>,
    pub freezes: Vec<HeldFreeze>,
    pub addons: Vec<HeldAddon>,
    pub shares: Vec<HeldShare>,
    /// What is planned, soonest first.
    pub ahead: Vec<MembershipEntry>,
}

pub struct Beyond {
    pub holder: Option<Uuid>,
    pub entry: MembershipEntry,
    /// It has to be made once more when Harbor runs this membership again and no other system has it.
    pub again: bool,
}

/// Changes made in Harbor that no row of an export shows: what is planned, extras, shared bills, free
/// days, prices for a while, fees, and a sale taken back.
pub async fn beyond_the_rows(db: &mut PgConnection, ids: &[Uuid]) -> Result<Vec<Beyond>> {
    let mut out = Vec::new();
    let billed: HashSet<String> = sqlx::query_scalar(
        "SELECT l.once_key FROM billing.invoice_line l JOIN memberships.membership_change c ON l.once_key = 'once:' || c.id WHERE c.membership_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(&mut *db)
    .await?
    .into_iter()
    .collect();
    for r in store::load(db, ids, Utc::now()).await? {
        let names = Names::load(db, std::slice::from_ref(&r)).await?;
        let person = super::changes::holder(&r, &r.built()?.life);
        let hidden: Vec<Uuid> = r
            .changes
            .iter()
            .filter(|c| {
                let apart = matches!(
                    c.details.0,
                    What::BuyOut { .. }
                        | What::CoolOff
                        | What::Freeze { fee_minor: 1.., .. }
                        | What::FreeDays { .. }
                        | What::Price { until: Some(_), .. }
                        | What::AddAddon { .. }
                        | What::EndAddon { .. }
                        | What::StartShare { .. }
                        | What::EndShare
                );
                c.state == "scheduled" || c.state == "done" && apart
            })
            .map(|c| c.id)
            .collect();
        let once: Vec<Uuid> =
            r.changes.iter().filter(|c| matches!(c.details.0, What::BuyOut { .. } | What::Freeze { once_on: Some(_), .. })).map(|c| c.id).collect();
        out.extend(entries(&r, &names, &HashSet::new())?.into_iter().filter(|e| hidden.contains(&e.id)).map(|mut e| {
            let mut again = e.state == "scheduled" || !matches!(e.kind.as_str(), "cool_off" | "freeze" | "end_addon" | "end_share");
            if once.contains(&e.id) {
                let done = billed.contains(&format!("once:{}", e.id));
                e.text = format!("{} {}", e.text, if done { "Harbor has billed this." } else { "Nobody has billed this yet." });
                again = !done;
            }
            Beyond { holder: person, entry: e, again }
        }));
    }
    Ok(out)
}

fn entries(r: &Record, names: &Names, on_no_bill: &HashSet<Uuid>) -> Result<Vec<MembershipEntry>> {
    let built = r.built()?;
    let plan = |on: NaiveDate| built.life.term_on(on).plan.clone();
    let by = |v: &Value| v["name"].as_str().unwrap_or("Harbor").to_string();
    let mut out: Vec<MembershipEntry> = r
        .changes
        .iter()
        .map(|c| {
            let (title, text) = describe(&c.details.0, r, names);
            let idle = built.idle.iter().find(|i| i.0 == c.id).map(|i| i.1.clone());
            // Day after the last one is when a cancel takes effect. People think of the last day.
            let ends = matches!(c.details.0, What::Cancel { .. } | What::BuyOut { .. }) && c.effective_on > r.row.starts_on;
            MembershipEntry {
                id: c.id,
                membership_id: Some(r.row.id),
                version: Some(r.row.version),
                kind: c.details.0.kind().into(),
                on: if ends { c.effective_on.pred_opt().unwrap_or(c.effective_on) } else { c.effective_on },
                title,
                text,
                reason: Some(c.reason.clone()),
                reason_name: c.reason_name.clone(),
                by: by(&c.made_by),
                at: c.made_at,
                state: if c.state == "scheduled" && idle.is_some() { "passed_over".into() } else { c.state.clone() },
                why_not: idle.filter(|_| c.state != "undone"),
                undone_by: c.undone_by.as_ref().map(by),
                can_undo: can_undo(r, c, on_no_bill),
                waived: c.waived,
                plan: Some(plan(c.effective_on)),
            }
        })
        .collect();
    if r.row.how.as_deref() == Some("joined")
        && let (Some(who), Some(at)) = (&r.row.began_by, r.row.began_at)
    {
        out.push(MembershipEntry {
            id: r.row.id,
            membership_id: Some(r.row.id),
            version: None,
            kind: "join".into(),
            on: r.row.starts_on,
            title: "Join".into(),
            text: format!("{} at {}.", r.start.terms[0].plan, names.of(r.start.terms[0].club_id)),
            reason: r.row.began_reason.clone(),
            reason_name: None,
            by: by(who),
            at,
            state: if r.row.starts_on > r.today { "scheduled" } else { "done" }.into(),
            why_not: None,
            undone_by: None,
            can_undo: false,
            waived: false,
            plan: Some(r.start.terms[0].plan.clone()),
        });
    } else {
        out.push(MembershipEntry {
            id: r.row.id,
            membership_id: Some(r.row.id),
            version: None,
            kind: "start".into(),
            on: r.row.starts_on,
            title: if r.row.starts_on > r.today { "Starts" } else { "Started" }.into(),
            text: format!("{} at {}.", r.start.terms[0].plan, names.of(r.start.terms[0].club_id)),
            reason: None,
            reason_name: None,
            by: "Moved in".into(),
            at: r.row.starts_on.and_hms_opt(12, 0, 0).unwrap_or_default().and_utc(),
            state: if r.row.starts_on > r.today { "scheduled" } else { "done" }.into(),
            why_not: None,
            undone_by: None,
            can_undo: false,
            waived: false,
            plan: Some(r.start.terms[0].plan.clone()),
        });
    }
    Ok(out)
}

/// The days that come by themselves: a freeze that ends, a last day. Shown with what people planned.
fn by_itself(r: &Record, planned: &[MembershipEntry]) -> Result<Vec<MembershipEntry>> {
    let life = r.built()?.life;
    let entry = |kind: &str, on: NaiveDate, title: &str, text: String| MembershipEntry {
        id: r.row.id,
        membership_id: Some(r.row.id),
        version: None,
        kind: kind.into(),
        on,
        title: title.into(),
        text,
        reason: None,
        reason_name: None,
        by: "Harbor".into(),
        at: Utc::now(),
        state: "scheduled".into(),
        why_not: None,
        undone_by: None,
        can_undo: false,
        waived: false,
        plan: Some(life.term_on(on).plan.clone()),
    };
    let mut out = Vec::new();
    let open = |d: NaiveDate| d > r.today && life.ends_on.is_none_or(|e| d <= e);
    for f in &life.freezes {
        if let Some(back) = f.to.and_then(|t| t.succ_opt()).filter(|d| open(*d) && life.freeze_on(*d).is_none()) {
            out.push(entry("active_again", back, "Active again", "The freeze is over.".into()));
        }
    }
    // A price from a file holds from the first day that was not billed.
    let from_a_file = |p: &Price| p.reason == "imported" && p.from > life.starts_on;
    for p in life.prices.iter().chain(&life.extras).filter(|p| (p.reason == "set_before" || from_a_file(p)) && open(p.from)) {
        let price = super::words::amount(life.price_on(p.from), &r.row.currency);
        let why = if from_a_file(p) { "as the last import brought it" } else { "as was set before it was moved in" };
        out.push(entry("price", p.from, "Another price", format!("{price}, {why}.")));
    }
    for p in &life.extras {
        if let Some(back) = p.to.and_then(|t| t.succ_opt()).filter(|d| open(*d) && life.extra_on(*d).is_none()) {
            let price = super::words::amount(life.price_on(back), &r.row.currency);
            out.push(entry("usual_price", back, "Usual price again", format!("{price}, as the price for a while is over.")));
        }
    }
    let told = planned.iter().any(|e| ["cancel", "buy_out"].contains(&e.kind.as_str()) && Some(e.on) == life.ends_on);
    if let Some(end) = life.ends_on.filter(|e| *e >= r.today && !told && life.void_from.is_none()) {
        out.push(entry("end", end, "Last day", "Nothing renews it.".into()));
    }
    Ok(out)
}

async fn held(db: &mut PgConnection, records: &[Record]) -> Result<Vec<HeldMembership>> {
    let names = Names::load(db, records).await?;
    let ids: Vec<Uuid> = records.iter().map(|r| r.row.id).collect();
    let late: HashSet<Uuid> = sqlx::query_scalar("SELECT job_id FROM platform.job_try WHERE kind = 'membership' AND job_id = ANY($1)")
        .bind(ids)
        .fetch_all(&mut *db)
        .await?
        .into_iter()
        .collect();
    let mut out = Vec::with_capacity(records.len());
    for r in records {
        let built = r.built()?;
        let (raw, day) = (&built.life, r.today.max(r.row.starts_on));
        let life = r.current(built.life.clone());
        let shown = life.trimmed();
        let term = life.term_on(day);
        let (payer_id,): (Uuid,) = sqlx::query_as("SELECT person_id FROM billing.account WHERE id = $1").bind(term.account_id).fetch_one(&mut *db).await?;
        let approvers: Vec<Uuid> = life.prices.iter().chain(&life.extras).filter_map(|p| p.approved_by).collect();
        let approvers: std::collections::HashMap<Uuid, String> =
            sqlx::query_as("SELECT id, name FROM platform.staff_user WHERE id = ANY($1)").bind(approvers).fetch_all(&mut *db).await?.into_iter().collect();
        let mut ahead: Vec<MembershipEntry> = entries(r, &names, &on_no_bill(db, &[r.row.id]).await?)?
            .into_iter()
            .filter(|e| matches!(e.state.as_str(), "scheduled" | "passed_over") && e.on >= r.today)
            .collect();
        ahead.extend(by_itself(r, &ahead)?);
        ahead.sort_by_key(|e| e.on);
        let state = life.state_on(r.today);
        let ended = state == harbor_core::membership::State::Ended;
        let rules = Rules::of(db, r, term.plan_id, term.club_id, &term.currency, r.today).await?;
        let bought = match (r.row.how.as_deref(), r.row.began_at) {
            (Some("joined"), Some(at)) => store::today_in(&r.row.time_zone, at),
            _ => r.row.starts_on,
        };
        let leaving = rules.leaving();
        let cool_off = bought + chrono::Duration::days(leaving.cooling_days);
        let next = ahead::of(db, &r.known_as(&built.life)).await?;
        let price = |p: &Price, for_a_while: bool| HeldPrice {
            from: p.from,
            to: p.to,
            price_minor: if for_a_while { life.price_on(p.from) } else { p.amount_minor },
            code: p.reason.clone(),
            reason: names.code(&p.reason).into(),
            for_a_while,
            note: p.note.clone(),
            approved_by: p.approved_by.and_then(|a| approvers.get(&a).cloned()),
            versions: p.versions.clone(),
        };
        out.push(HeldMembership {
            id: r.row.id,
            version: r.row.version,
            today: r.today,
            state: state.text().into(),
            plan_id: term.plan_id,
            plan: term.plan.clone(),
            cadence: term.cadence.text().into(),
            club_id: term.club_id,
            club: names.of(term.club_id).into(),
            currency: term.currency.clone(),
            payer_id,
            payer: names.of(raw.term_on(day).account_id).into(),
            holder_id: holder(r, &shown),
            starts_on: r.row.starts_on,
            billed_through: r.row.billed_through,
            void: life.void_from.is_some(),
            not_updated_since: late.contains(&r.row.id).then(|| r.row.next_on.unwrap_or(r.today)).filter(|day| *day <= r.today),
            price_minor: life.price_on(life.ends_on.map_or(day, |e| day.min(e))),
            covers: term.covers,
            notice_days: term.notice_days,
            earliest_end: earliest_end(raw, r.today, &leaving),
            cool_off_until: (!ended && r.today <= cool_off).then_some(cool_off),
            freeze_kinds: if ended { Vec::new() } else { rules.freezes() },
            leaving,
            outlook: outlook(&life, r.today, next),
            people: shown
                .people
                .iter()
                .filter(|p| ended || p.to.is_none_or(|t| t >= r.today))
                .map(|p| HeldBy { person_id: p.person_id, name: names.of(p.person_id).into(), role: p.role.clone(), from: p.from, to: p.to })
                .collect(),
            prices: shown.prices.iter().map(|p| price(p, false)).chain(shown.extras.iter().map(|p| price(p, true))).collect(),
            freezes: shown
                .freezes
                .iter()
                .map(|f| HeldFreeze {
                    from: f.from,
                    to: f.to,
                    name: f.code.as_ref().map(|c| names.code(c).into()),
                    fee_minor: f.fee_minor,
                    note: f.note.clone(),
                })
                .collect(),
            addons: shown
                .addons
                .iter()
                .filter(|a| a.to.is_none_or(|t| t >= r.today))
                .map(|a| HeldAddon {
                    id: a.id,
                    name: a.name.clone(),
                    price_minor: a.amount_minor,
                    cadence: a.cadence.text().into(),
                    while_frozen: a.while_frozen,
                    from: a.from,
                    to: a.to,
                })
                .collect(),
            shares: shown
                .shares
                .iter()
                .map(|s| HeldShare { company_id: s.company_id, company: s.company.clone(), basis_points: s.basis_points, from: s.from, to: s.to })
                .collect(),
            ahead,
        });
    }
    Ok(out)
}

/// Memberships this person holds, is covered by or pays for. Those that still run come first.
async fn of_person(db: &mut PgConnection, person: Uuid, clubs: Option<Vec<Uuid>>) -> Result<Vec<Record>> {
    let ids: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT m.id FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
         WHERE (a.person_id = $1 OR m.id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = $1)) AND ($2::uuid[] IS NULL OR m.club_id = ANY($2))
         ORDER BY array_position(ARRAY['active', 'frozen', 'pending', 'ended'], m.state), m.starts_on DESC, m.id",
    )
    .bind(person)
    .bind(clubs)
    .fetch_all(&mut *db)
    .await?;
    store::load(db, &ids.into_iter().map(|i| i.0).collect::<Vec<_>>(), Utc::now()).await
}

/// Every membership of a person, with what is planned for each.
#[utoipa::path(get, path = "/v1/people/{id}/memberships", operation_id = "readPersonMemberships", tag = "Memberships", params(("id" = Uuid, Path)),
    responses((status = 200, body = [HeldMembership]), (status = 404, body = Problem)))]
pub async fn person(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Vec<HeldMembership>>> {
    let clubs = caller.clubs("memberships.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::seen(&mut db, &caller, "memberships.read", id).await?;
    let records = of_person(&mut db, id, clubs).await?;
    Ok(Json(held(&mut db, &records).await?))
}

/// One membership.
#[utoipa::path(get, path = "/v1/memberships/{id}", operation_id = "readMembership", tag = "Memberships", params(("id" = Uuid, Path)),
    responses((status = 200, body = HeldMembership), (status = 404, body = Problem)))]
pub async fn one(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<HeldMembership>> {
    caller.need_any(&["memberships.read"])?;
    let mut db = app.pool.acquire().await?;
    let records = store::load(&mut db, &[id], Utc::now()).await?;
    let r = records.first().ok_or_else(|| Error::not_found("membership"))?;
    caller.need_of("memberships.read", r.row.club_id, "membership")?;
    held(&mut db, &records).await?.pop().map(Json).ok_or_else(|| Error::not_found("membership"))
}

#[derive(Serialize, ToSchema)]
pub struct Timeline {
    /// What is ahead, soonest first.
    pub ahead: Vec<MembershipEntry>,
    /// What was done, latest first.
    pub past: Vec<MembershipEntry>,
}

/// Everything that was done to a person's memberships, household and record, and what is planned.
#[utoipa::path(get, path = "/v1/people/{id}/timeline", operation_id = "readTimeline", tag = "Memberships", params(("id" = Uuid, Path)),
    responses((status = 200, body = Timeline), (status = 404, body = Problem)))]
pub async fn timeline(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Timeline>> {
    let clubs = caller.clubs("memberships.read")?;
    let sees = caller.clubs("people.read")?;
    let mut db = app.pool.acquire().await?;
    let id = people::known_at(&mut db, id, &sees).await?;
    let records = of_person(&mut db, id, clubs).await?;
    let names = Names::load(&mut db, &records).await?;
    let (mut ahead, mut past) = (Vec::new(), Vec::new());
    let open = on_no_bill(&mut db, &records.iter().map(|r| r.row.id).collect::<Vec<_>>()).await?;
    for r in &records {
        let all = entries(r, &names, &open)?;
        let (later, before): (Vec<_>, Vec<_>) = all.into_iter().partition(|e| e.on >= r.today && matches!(e.state.as_str(), "scheduled" | "passed_over"));
        ahead.extend(by_itself(r, &later)?);
        ahead.extend(later);
        past.extend(before);
    }
    let given_back = store::given_back(&mut db, &records).await?;
    let names = Names::load(&mut db, &given_back).await?;
    for r in &given_back {
        past.extend(entries(r, &names, &HashSet::new())?.into_iter().filter(|e| e.kind != "start").map(|mut e| {
            if matches!(e.state.as_str(), "scheduled" | "passed_over") {
                e.state = "passed_over".into();
                e.why_not = e.why_not.or(Some("It was given back to the other system before.".into()));
            }
            MembershipEntry { version: None, can_undo: false, ..e }
        }));
    }
    // One that was sold here began that way, whatever is known of it since.
    let joined: HashSet<Uuid> = past.iter().filter(|e| e.kind == "join").map(|e| e.id).collect();
    past.retain(|e| e.kind != "start" || !joined.contains(&e.id));
    #[derive(FromRow)]
    struct Logged {
        id: Uuid,
        occurred_at: DateTime<Utc>,
        on: NaiveDate,
        actor: Value,
        action: String,
        before: Option<Value>,
        after: Option<Value>,
    }
    let logged: Vec<Logged> = sqlx::query_as(
        "SELECT l.id, l.occurred_at, coalesce(platform.local(l.occurred_at, c.zone_moments, c.zone_offsets), l.occurred_at AT TIME ZONE 'UTC')::date AS on, l.actor, l.action, l.before, l.after
         FROM platform.audit_log l LEFT JOIN platform.club c ON c.id = (SELECT home_club_id FROM people.person WHERE id = $1)
         WHERE l.person_id IN (SELECT id FROM people.person WHERE id = $1 OR merged_into = $1)
           AND (split_part(l.action, '.', 1) IN ('household', 'relationship', 'person', 'block', 'company') OR (l.action = 'member.signed_out' AND l.subject_type = 'person')) ORDER BY l.occurred_at DESC, l.id DESC LIMIT 200",
    )
    .bind(id)
    .fetch_all(&mut *db)
    .await?;
    for l in logged {
        let after = l.after.unwrap_or_default();
        let (title, text) = match l.action.as_str() {
            "person.created" => ("Added", String::new()),
            "person.updated" => {
                let was = l.before.unwrap_or_default();
                let word = |v: &Value| v.as_str().filter(|s| !s.is_empty()).unwrap_or("empty").to_string();
                let said = after.as_object().into_iter().flatten().map(|(k, v)| format!("{}: {}, now {}", k.replace('_', " "), word(&was[k]), word(v)));
                ("Details changed", said.collect::<Vec<_>>().join(". "))
            }
            "person.adult_said" => {
                let title = match after["adult_said"].as_bool() {
                    Some(true) => "Said they are an adult",
                    Some(false) => "Said they are a child",
                    None => "Took back whether they are an adult",
                };
                (title, after["reason"].as_str().unwrap_or_default().to_string())
            }
            "member.signed_out" => ("Signed out everywhere", String::new()),
            _ => (after["title"].as_str().unwrap_or("Changed"), after["says"].as_str().unwrap_or_default().to_string()),
        };
        past.push(MembershipEntry {
            id: l.id,
            membership_id: None,
            version: None,
            kind: l.action.split('.').next().unwrap_or_default().into(),
            on: l.on,
            title: title.into(),
            text,
            reason: after["reason"].as_str().map(Into::into),
            reason_name: None,
            by: l.actor["name"].as_str().unwrap_or("Harbor").into(),
            at: l.occurred_at,
            state: "done".into(),
            why_not: None,
            undone_by: None,
            can_undo: false,
            waived: false,
            plan: None,
        });
    }
    ahead.sort_by_key(|e| e.on);
    past.sort_by_key(|e| std::cmp::Reverse((e.at, e.id)));
    Ok(Json(Timeline { ahead, past }))
}

#[derive(Serialize, ToSchema)]
pub struct Upcoming {
    #[serde(flatten)]
    pub entry: MembershipEntry,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub club_id: Uuid,
    pub club: String,
}

#[derive(Serialize, ToSchema)]
pub struct UpcomingPage {
    pub changes: Vec<Upcoming>,
    /// Send this back as `after` for more.
    pub next: Option<String>,
    /// How many there are by kind, for the same club.
    pub kinds: Vec<KindCount>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct KindCount {
    pub kind: String,
    pub count: i64,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Ahead {
    pub club_id: Option<Uuid>,
    /// Such as `cancel` or `freeze`.
    pub kind: Option<String>,
    pub until: Option<NaiveDate>,
    pub after: Option<String>,
    pub limit: Option<i64>,
}

/// Planned changes in words, in the order they are given in: the id of each, and the membership it is for.
pub(super) async fn told(db: &mut PgConnection, wanted: &[(Uuid, Uuid)]) -> Result<Vec<Upcoming>> {
    let mut ids: Vec<Uuid> = wanted.iter().map(|w| w.1).collect();
    ids.sort();
    ids.dedup();
    let records = store::load(db, &ids, Utc::now()).await?;
    let names = Names::load(db, &records).await?;
    let mut by_id = std::collections::HashMap::new();
    let open = on_no_bill(db, &ids).await?;
    for r in &records {
        let life = r.built()?.life;
        for entry in entries(r, &names, &open)? {
            let person_id = holder(r, &life.trimmed());
            let (person, club_id) = (person_id.map(|p| names.of(p).into()), r.row.club_id);
            by_id.insert(entry.id, Upcoming { entry, person_id, person, club_id, club: names.of(club_id).into() });
        }
    }
    Ok(wanted.iter().filter_map(|w| by_id.remove(&w.0)).collect())
}

/// Every planned change, soonest first.
#[utoipa::path(get, path = "/v1/membership-changes", operation_id = "listUpcomingChanges", tag = "Memberships", params(Ahead), responses((status = 200, body = UpcomingPage)))]
pub async fn upcoming(State(app): State<App>, caller: Caller, Query(q): Query<Ahead>) -> Result<Json<UpcomingPage>> {
    let clubs = overlap(caller.clubs("memberships.read")?, caller.clubs_of(SEEN_BY)?);
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let after = match q.after.as_deref().map(|a| a.split_once('_').and_then(|(d, i)| Some((d.parse::<NaiveDate>().ok()?, i.parse::<Uuid>().ok()?)))) {
        None => None,
        Some(Some(at)) => Some(at),
        Some(None) => return Err(Error::invalid("after", "Start from the first page again.")),
    };
    let mut db = app.pool.acquire().await?;
    let mut found: Vec<(Uuid, NaiveDate, Uuid)> = sqlx::query_as(
        "SELECT c.id, c.effective_on, c.membership_id FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
         WHERE c.state = 'scheduled' AND m.state <> 'ended' AND ($1::uuid IS NULL OR m.club_id = $1) AND ($2::text IS NULL OR c.kind = $2) AND ($3::date IS NULL OR c.effective_on <= $3)
           AND ($4::uuid[] IS NULL OR m.club_id = ANY($4)) AND ($5::date IS NULL OR (c.effective_on, c.id) > ($5, $6)) ORDER BY c.effective_on, c.id LIMIT $7",
    )
    .bind(q.club_id)
    .bind(&q.kind)
    .bind(q.until)
    .bind(&clubs)
    .bind(after.map(|a| a.0))
    .bind(after.map(|a| a.1))
    .bind(limit + 1)
    .fetch_all(&mut *db)
    .await?;
    let more = found.len() as i64 > limit;
    found.truncate(limit as usize);
    let next = found.last().filter(|_| more).map(|f| format!("{}_{}", f.1, f.0));
    let changes = told(&mut db, &found.iter().map(|f| (f.0, f.2)).collect::<Vec<_>>()).await?;
    let kinds = sqlx::query_as(
        "SELECT c.kind, count(*) AS count FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id
         WHERE c.state = 'scheduled' AND m.state <> 'ended' AND ($1::uuid IS NULL OR m.club_id = $1) AND ($2::uuid[] IS NULL OR m.club_id = ANY($2)) GROUP BY c.kind ORDER BY count DESC, c.kind",
    )
    .bind(q.club_id)
    .bind(&clubs)
    .fetch_all(&mut *db)
    .await?;
    Ok(Json(UpcomingPage { changes, next, kinds }))
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct PriceReason {
    pub code: String,
    pub name: String,
    /// A membership at no cost, which someone has to approve.
    pub is_free: bool,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct Approver {
    pub id: Uuid,
    pub name: String,
}

/// An extra that members have now, to offer again.
#[derive(Serialize, FromRow, ToSchema)]
pub struct KnownAddon {
    pub name: String,
    pub price_minor: i64,
    pub currency: String,
    pub cadence: String,
    pub while_frozen: bool,
}

/// What staff choose from when they change a membership.
#[derive(Serialize, ToSchema)]
pub struct Choices {
    pub price_reasons: Vec<PriceReason>,
    /// Why somebody leaves or freezes.
    pub reasons: Vec<ChangeReason>,
    pub approvers: Vec<Approver>,
    pub addons: Vec<KnownAddon>,
}

#[derive(Serialize, FromRow, ToSchema)]
pub struct ChangeReason {
    /// Send this as `reason_id`.
    pub id: Uuid,
    pub name: String,
    pub for_leaving: bool,
    pub for_freezing: bool,
}

#[utoipa::path(get, path = "/v1/membership-choices", operation_id = "readMembershipChoices", tag = "Memberships", responses((status = 200, body = Choices)))]
pub async fn choices(State(app): State<App>, caller: Caller) -> Result<Json<Choices>> {
    caller.need_any(&["memberships.read"])?;
    Ok(Json(Choices {
        price_reasons: sqlx::query_as("SELECT code, name, is_free FROM memberships.price_reason WHERE by_hand ORDER BY position, code")
            .fetch_all(&app.pool)
            .await?,
        reasons: sqlx::query_as("SELECT id, name, for_leaving, for_freezing FROM memberships.reason WHERE offered ORDER BY sort, name")
            .fetch_all(&app.pool)
            .await?,
        approvers: sqlx::query_as("SELECT id, name FROM platform.staff_user WHERE disabled_at IS NULL ORDER BY name, id").fetch_all(&app.pool).await?,
        addons: sqlx::query_as(
            "SELECT name, amount_minor AS price_minor, currency::text AS currency, cadence, while_frozen FROM memberships.membership_addon
             WHERE ends_on IS NULL GROUP BY 1, 2, 3, 4, 5 ORDER BY count(*) DESC, name LIMIT 12",
        )
        .fetch_all(&app.pool)
        .await?,
    }))
}

/// A membership that is frozen now, with nothing that says until when.
#[derive(Serialize, FromRow, ToSchema)]
pub struct EndlessFreeze {
    pub membership_id: Uuid,
    pub person_id: Option<Uuid>,
    pub person: Option<String>,
    pub club_id: Uuid,
    pub club: String,
    pub plan: String,
    /// Null when it was moved in as frozen and nothing said since when.
    pub since: Option<NaiveDate>,
    /// It came from another system, and was not made in Harbor.
    pub moved_in: bool,
    /// What is charged for each month of it.
    pub fee_minor: i64,
    pub currency: String,
}

#[derive(Serialize, ToSchema)]
pub struct EndlessFreezes {
    pub freezes: Vec<EndlessFreeze>,
    /// Send this back as `after` for more.
    pub next: Option<Uuid>,
    /// How many came from another system, for the same club.
    pub moved_in: i64,
    /// How many were made in Harbor, for the same club.
    pub made_here: i64,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Endless {
    pub club_id: Option<Uuid>,
    /// Only those that came from another system, or only those made in Harbor.
    pub moved_in: Option<bool>,
    pub after: Option<Uuid>,
    pub limit: Option<i64>,
}

/// Memberships whose freeze has no last day. Nobody pays for the plan until somebody ends it.
#[utoipa::path(get, path = "/v1/endless-freezes", operation_id = "listEndlessFreezes", tag = "Memberships", params(Endless), responses((status = 200, body = EndlessFreezes)))]
pub async fn endless(State(app): State<App>, caller: Caller, Query(q): Query<Endless>) -> Result<Json<EndlessFreezes>> {
    let clubs = caller.clubs("memberships.read")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut freezes: Vec<EndlessFreeze> = sqlx::query_as(
        "SELECT e.membership_id, p.id AS person_id, p.first_name || ' ' || p.last_name AS person, e.club_id, c.name AS club, pl.name AS plan, e.since, e.moved_in, e.fee_minor, a.currency::text AS currency
         FROM memberships.endless_freeze e JOIN memberships.membership m ON m.id = e.membership_id JOIN platform.club c ON c.id = e.club_id JOIN catalog.plan pl ON pl.id = m.plan_id
         JOIN billing.account a ON a.id = e.account_id
         LEFT JOIN people.person p ON p.id = e.person_id
         WHERE ($1::uuid IS NULL OR e.club_id = $1) AND ($2::uuid[] IS NULL OR e.club_id = ANY($2)) AND ($3::boolean IS NULL OR e.moved_in = $3) AND ($4::uuid IS NULL OR e.membership_id > $4)
         ORDER BY e.membership_id LIMIT $5",
    )
    .bind(q.club_id)
    .bind(&clubs)
    .bind(q.moved_in)
    .bind(q.after)
    .bind(limit + 1)
    .fetch_all(&app.pool)
    .await?;
    let more = freezes.len() as i64 > limit;
    freezes.truncate(limit as usize);
    let next = freezes.last().filter(|_| more).map(|f| f.membership_id);
    let (moved_in, made_here): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE moved_in), count(*) FILTER (WHERE NOT moved_in) FROM memberships.endless_freeze
         WHERE ($1::uuid IS NULL OR club_id = $1) AND ($2::uuid[] IS NULL OR club_id = ANY($2))",
    )
    .bind(q.club_id)
    .bind(&clubs)
    .fetch_one(&app.pool)
    .await?;
    Ok(Json(EndlessFreezes { freezes, next, moved_in, made_here }))
}
