//! Writing everything back out in the import format.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use harbor_core::check::Folder;
use harbor_core::format::{self, FILES, HARBOR_SOURCE, Kind};
use harbor_core::money;
use serde::Serialize;
use serde_json::json;
use sqlx::{PgPool, Row};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::app::{App, Job};
use crate::auth::Caller;
use crate::change::{self, Answer, Begin, audit};
use crate::error::{Error, Problem, Result};
use crate::imports::zip_up;

/// One query for each file. Every column comes back as text under its name in the format.
pub(crate) fn query(file: &str) -> &'static str {
    match file {
        "clubs" => "SELECT id::text, name, time_zone, currency::text, country::text FROM platform.club ORDER BY platform.club.id",
        "people" => "SELECT id::text, first_name, last_name, preferred_name, birth_date::text, adult_said::text, category, home_club_id::text, status, joined_on::text FROM people.person ORDER BY person.id",
        // A company is about nobody in particular, which is what the empty person says to whoever looks for one.
        "companies" => "SELECT c.id::text, NULL::text AS person_id, c.name, c.tax_number, c.address, c.contact_name, c.contact_email, c.bill_email, a.collect, a.terms_days::text, a.po_number
            FROM people.company c LEFT JOIN LATERAL (SELECT collect, terms_days, po_number FROM billing.account WHERE company_id = c.id ORDER BY created_at, id LIMIT 1) a ON true ORDER BY c.id",
        "old_ids" => "SELECT id::text, person_id::text, system, value FROM people.person_external_ref ORDER BY person_external_ref.id",
        "contacts" => "SELECT id::text, person_id::text, kind, value, label, line1, line2, city, region, postal_code, country::text, is_primary::text FROM people.person_contact WHERE ended_at IS NULL ORDER BY person_contact.id",
        "households" => "SELECT id::text, name, primary_person_id::text FROM people.household ORDER BY household.id",
        "household_members" => "SELECT id::text, household_id::text, person_id::text, role, joined_on::text, left_on::text FROM people.household_member ORDER BY household_member.id",
        "relationships" => "SELECT id::text, from_person_id::text, to_person_id::text, kind, array_to_string(rights, ' ') AS rights, starts_on::text, ends_on::text FROM people.relationship ORDER BY relationship.id",
        "plans" => "SELECT id::text, name, description, billing_cadence, commitment_months::text, notice_days::text, people_covered::text FROM catalog.plan ORDER BY plan.id",
        "memberships" => "SELECT m.id::text, m.plan_id::text, m.club_id::text, a.person_id::text AS payer_person_id, m.state, m.starts_on::text, m.ends_on::text, m.commitment_ends_on::text,
              memberships.notice_signed(m.id)::text AS notice_days, CASE WHEN m.billed_through IS NOT NULL THEN m.billed_through::text
              WHEN NOT EXISTS (SELECT 1 FROM billing.billed_days WHERE membership_id = m.id AND addon_id IS NULL)
                AND NOT EXISTS (SELECT 1 FROM platform.import_record WHERE target_id = m.id AND file = 'memberships') THEN 'never' END AS billed_through,
            coalesce((SELECT amount_minor FROM memberships.membership_price_line WHERE membership_id = m.id AND reason = 'imported' AND NOT EXISTS (SELECT 1 FROM memberships.membership_start WHERE membership_id = m.id)),
              (SELECT x.usual_minor FROM memberships.price_on(m.id, platform.today(m.club_id)) x), 0)::text AS amount, a.currency::text,
            CASE WHEN m.payment_method_id IS NULL THEN m.payment_method_was ELSE (SELECT id::text FROM billing.payment_method WHERE id = m.payment_method_id AND ended_at IS NULL) END AS payment_method_id
            FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id ORDER BY m.id",
        "membership_payers" => "SELECT x.id::text, x.membership_id::text, x.person_id::text, x.company_id::text, x.pays, x.amount::text, x.currency, x.percent, x.starts_on::text, x.ends_on::text, x.note FROM (
              SELECT s.id, s.membership_id, a.person_id, a.company_id, CASE WHEN s.rest THEN 'rest' WHEN s.share_ppm IS NOT NULL THEN 'percent' ELSE 'amount' END AS pays, s.amount_minor AS amount,
                CASE WHEN s.amount_minor IS NOT NULL THEN a.currency::text END AS currency, CASE WHEN NOT s.rest THEN trim_scale(s.share_ppm / 10000.0)::text END AS percent,
                CASE WHEN NOT s.rest THEN s.starts_on END AS starts_on, CASE WHEN NOT s.rest THEN s.ends_on END AS ends_on, s.note, s.created_at AS made_at
              FROM billing.split s JOIN billing.account a ON a.id = s.account_id
              UNION ALL
              SELECT s.id, s.membership_id, NULL, s.company_id, 'percent', NULL, NULL, trim_scale(s.basis_points / 100.0)::text, s.starts_on, s.ends_on, NULL, NULL FROM memberships.membership_share s
              UNION ALL
              SELECT m.id, m.id, a.person_id, NULL, 'rest', NULL, NULL, NULL, NULL, NULL, NULL, 'infinity' FROM memberships.membership m JOIN billing.account a ON a.id = m.account_id
              WHERE NOT EXISTS (SELECT 1 FROM billing.split WHERE membership_id = m.id AND rest)
                AND (EXISTS (SELECT 1 FROM billing.split WHERE membership_id = m.id) OR EXISTS (SELECT 1 FROM memberships.membership_share WHERE membership_id = m.id))
            ) x ORDER BY x.membership_id, x.made_at NULLS FIRST, x.id",
        "membership_people" => "SELECT id::text, membership_id::text, person_id::text, role, starts_on::text, ends_on::text FROM memberships.membership_person ORDER BY membership_person.id",
        "freezes" => "SELECT id::text, membership_id::text, starts_on::text, ends_on::text, reason FROM memberships.membership_freeze WHERE NOT undated ORDER BY membership_freeze.id",
        "payment_methods" => "SELECT p.id::text, a.person_id::text AS payer_person_id, a.company_id::text AS payer_company_id, a.club_id::text, provider, token_ref, payer_ref, kind, label, expires_on::text, is_default::text,
            last_four, agreed_on::text, ended_on::text, merchant_account
            FROM billing.payment_method p JOIN billing.account a ON a.id = p.account_id WHERE p.ended_at IS NULL ORDER BY p.id",
        "balances" => "SELECT o.id::text, a.person_id::text, a.company_id::text, a.club_id::text, coalesce((SELECT sum(amount_minor) FROM billing.ledger_entry WHERE account_id = a.id AND ledger_code = 'receivable'), 0)::text AS amount,
            a.currency::text, o.as_of::text FROM billing.opening_balance o JOIN billing.account a ON a.id = o.account_id ORDER BY o.id",
        "price_changes" => "SELECT id::text, membership_id::text, starts_on::text, ends_on::text, amount_minor::text AS amount, currency, reason FROM (
              SELECT b.id, b.membership_id, b.starts_on, b.ends_on, b.amount_minor, a.currency::text, b.reason
                FROM memberships.brought_price b JOIN memberships.membership m ON m.id = b.membership_id JOIN billing.account a ON a.id = m.account_id
              UNION ALL SELECT c.id, c.membership_id, c.effective_on, (c.details ->> 'until')::date, CASE c.kind WHEN 'free_days' THEN 0 ELSE (c.details ->> 'amount_minor')::bigint END, a.currency::text, c.reason
                FROM memberships.membership_change c JOIN memberships.membership m ON m.id = c.membership_id JOIN billing.account a ON a.id = m.account_id
                WHERE c.kind IN ('price', 'change_plan', 'transfer_club', 'free_days') AND c.state NOT IN ('undone', 'passed_over')) x ORDER BY id",
        "invoices" => "SELECT i.id::text, a.person_id::text AS payer_person_id, a.club_id::text, membership_id::text, number, description, issued_on::text, due_on::text, period_from::text, period_to::text,
            amount_minor::text AS amount, open_minor::text AS open, a.currency::text FROM billing.old_invoice i JOIN billing.account a ON a.id = i.account_id WHERE a.person_id IS NOT NULL ORDER BY i.id",
        "payments" => "SELECT p.id::text, a.person_id::text AS payer_person_id, a.club_id::text, membership_id::text, invoice_id::text, paid_on::text, period_from::text, period_to::text, kind, cause, result,
            amount_minor::text AS amount, refunded_minor::text AS refunded, a.currency::text, coalesce(method_id::text, method_was) AS payment_method_id, provider, payment_ref, merchant_account, dispute
            FROM billing.old_payment p JOIN billing.account a ON a.id = p.account_id WHERE a.person_id IS NOT NULL ORDER BY p.id",
        "notes" => "SELECT id::text, person_id::text, body, author, to_char(written_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS written_at FROM people.person_note ORDER BY person_note.id",
        "class_types" => "SELECT id::text, name, description, minutes::text, capacity::text FROM bookings.activity WHERE kind IN (SELECT code FROM bookings.activity_kind WHERE books = 'place') ORDER BY activity.id",
        "rooms" => "SELECT id::text, club_id::text, name, holds::text FROM bookings.space ORDER BY space.id",
        "coaches" => "SELECT id::text, name FROM bookings.instructor ORDER BY instructor.id",
        "class_series" => "SELECT p.id::text, p.activity_id::text AS class_type_id, p.club_id::text,
            (SELECT string_agg((ARRAY['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun'])[d], ' ' ORDER BY d) FROM unnest(p.weekdays) d) AS weekdays, to_char(p.at_time, 'HH24:MI') AS at_time,
            p.minutes::text, p.capacity::text, p.space_id::text AS room_id,
            (SELECT instructor_id::text FROM bookings.pattern_staff WHERE pattern_id = p.id AND live ORDER BY role = 'assistant', instructor_id LIMIT 1) AS coach_id, p.starts_on::text, p.ends_on::text
            FROM bookings.pattern p WHERE p.offering_id IS NULL ORDER BY p.id",
        "class_sessions" => "SELECT s.id::text, s.activity_id::text AS class_type_id, s.club_id::text, s.pattern_id::text AS series_id, s.pattern_date::text AS series_date,
            to_char(s.starts_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS starts_at, (extract(epoch FROM s.ends_at - s.starts_at) / 60)::int::text AS minutes, s.capacity::text, s.space_id::text AS room_id,
            (SELECT instructor_id::text FROM bookings.session_staff WHERE session_id = s.id AND removed_at IS NULL ORDER BY role = 'assistant', created_at, id LIMIT 1) AS coach_id,
            CASE WHEN s.state = 'cancelled' THEN 'cancelled' ELSE 'open' END AS state, s.cancel_reason
            FROM bookings.session s WHERE s.offering_id IS NULL AND s.state <> 'planned' AND s.activity_id IN (SELECT a.id FROM bookings.activity a JOIN bookings.activity_kind k ON k.code = a.kind WHERE k.books = 'place') ORDER BY s.id",
        "class_bookings" => "SELECT b.id::text, b.session_id::text, b.person_id::text, b.state, b.late::text, to_char(coalesce(b.waiting_since, b.created_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') AS booked_at
            FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id WHERE s.offering_id IS NULL AND s.state <> 'planned' AND s.activity_id IN (SELECT a.id FROM bookings.activity a JOIN bookings.activity_kind k ON k.code = a.kind WHERE k.books = 'place') ORDER BY b.id",
        other => unreachable!("{other} is not in the format"),
    }
}

/// Everything, as it stood at one moment, and how many rows it is.
pub async fn folder(pool: &PgPool) -> anyhow::Result<(Folder, i64)> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
    let mut out = Folder::from([(format::MANIFEST.to_string(), format::manifest(HARBOR_SOURCE).into_bytes())]);
    let mut total = 0;
    for file in FILES {
        let mut csv = csv::Writer::from_writer(Vec::new());
        csv.write_record(file.columns.iter().map(|c| c.name))?;
        for row in sqlx::query(query(file.name)).fetch_all(&mut *tx).await? {
            let mut record = Vec::with_capacity(file.columns.len());
            for c in file.columns {
                let mut value: String = row.try_get::<Option<String>, _>(c.name)?.unwrap_or_default();
                if c.kind == Kind::Money && !value.is_empty() {
                    value = money::format(value.parse()?, &row.try_get::<String, _>("currency")?);
                }
                record.push(value);
            }
            csv.write_record(record)?;
            total += 1;
        }
        out.insert(format!("{}.csv", file.name), csv.into_inner()?);
    }
    Ok((out, total))
}

/// Writes one that was asked for. A failure leaves it to be begun again.
pub async fn run(app: &App, id: Uuid) -> Result<()> {
    if sqlx::query("SELECT 1 FROM platform.export WHERE id = $1 AND state = 'writing'").bind(id).fetch_optional(&app.pool).await?.is_none() {
        return Ok(());
    }
    let person: Option<Uuid> =
        sqlx::query_scalar("SELECT person_id FROM platform.export_person WHERE export_id = $1").bind(id).fetch_optional(&app.pool).await?;
    let (folder, rows) = match person {
        Some(person) => crate::keeping::everything(app, person).await?,
        None => folder(&app.pool).await?,
    };
    let bytes = tokio::task::spawn_blocking(move || zip_up(&folder)).await.map_err(anyhow::Error::from)??;
    let key = format!("exports/{id}.zip");
    let size = bytes.len() as i64;
    app.files.put(&key, bytes).await?;
    sqlx::query(
        "UPDATE platform.export SET state = 'done', object_key = $2, size_bytes = $3, rows_total = $4, finished_at = now() WHERE id = $1 AND state = 'writing'",
    )
    .bind(id)
    .bind(key)
    .bind(size)
    .bind(rows)
    .execute(&app.pool)
    .await?;
    Ok(())
}

#[derive(Serialize, ToSchema)]
pub struct Export {
    pub id: Uuid,
    /// `writing`, `done` or `failed`.
    pub state: String,
    pub rows: Option<i64>,
    pub size: Option<i64>,
    /// Where to get the zip, once it is done. Good for a day.
    pub url: Option<String>,
    /// Why there is none, once Harbor has given up.
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    /// When it was asked for first. One about a person keeps this when it is asked for again because the one before never came.
    pub asked_at: DateTime<Utc>,
}

/// Write everything out as a zip in the import format.
#[utoipa::path(post, path = "/v1/exports", operation_id = "startExport", tag = "Moving data", responses((status = 202, body = Export)))]
pub async fn create(State(app): State<App>, caller: Caller, headers: HeaderMap) -> Result<Answer> {
    caller.may_take_all()?;
    caller.just_proved()?;
    let mut change = match change::begin(&app, &caller, &headers, &json!({}), "POST /v1/exports").await? {
        Begin::New(change) => change,
        Begin::Repeat(answer) => return Ok(answer),
    };
    let tx = &mut change.tx;
    if let Some(place) = &app.place {
        place.allow_export(tx).await?;
    }
    let id = Uuid::now_v7();
    let actor = caller.actor();
    let (created_at,): (DateTime<Utc>,) = sqlx::query_as("INSERT INTO platform.export (id, state, started_by) VALUES ($1, 'writing', $2) RETURNING created_at")
        .bind(id)
        .bind(&actor)
        .fetch_one(&mut **tx)
        .await?;
    audit(tx, &actor, "export.started", ("export", id), None, None, None).await?;
    let answer = Answer::new(
        StatusCode::ACCEPTED,
        1,
        &Export { id, state: "writing".into(), rows: None, size: None, url: None, reason: None, created_at, asked_at: created_at },
    )?;
    let answer = change.finish(&app, answer).await?;
    app.start(Job::Export(id)).await?;
    Ok(answer)
}

#[utoipa::path(get, path = "/v1/exports/{id}", operation_id = "readExport", tag = "Moving data", params(("id" = Uuid, Path)), responses((status = 200, body = Export), (status = 404, body = Problem)))]
pub async fn read(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<Export>> {
    caller.need("export.read")?;
    let r = sqlx::query(
        "SELECT e.state, e.rows_total, e.size_bytes, e.file_removed_at, e.created_at, coalesce(p.asked_at, e.created_at) AS asked_at, p.person_id, t.reason FROM platform.export e LEFT JOIN platform.export_person p ON p.export_id = e.id
           LEFT JOIN platform.job_try t ON t.kind = 'export' AND t.job_id = e.id WHERE e.id = $1",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    may_see(&caller, r.as_ref().and_then(|r| r.get("person_id")))?;
    let r = r.ok_or_else(|| Error::not_found("export"))?;
    let ready = r.get::<String, _>("state") == "done" && r.get::<Option<DateTime<Utc>>, _>("file_removed_at").is_none();
    Ok(Json(Export {
        id,
        state: r.get("state"),
        rows: r.get("rows_total"),
        size: r.get("size_bytes"),
        url: ready.then(|| format!("/v1/exports/{id}/file")),
        reason: r.get("reason"),
        created_at: r.get("created_at"),
        asked_at: r.get("asked_at"),
    }))
}

/// The copy of everything takes one permission, and what Harbor holds about one person another.
fn may_see(caller: &Caller, person: Option<Uuid>) -> Result<()> {
    if person.is_some() { caller.need("health.read") } else { caller.may_take_all() }
}

struct Zip {
    id: Uuid,
    key: String,
    name: String,
    /// Whose it is, when it is about one person.
    person: Option<Uuid>,
}

/// Finds the zip for whoever may have it now. A key fetches the copy of everything, and never what is about one person.
async fn zip(app: &App, caller: &Caller, id: Uuid) -> Result<Zip> {
    caller.need("export.read")?;
    let found: Option<(Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT CASE WHEN e.state = 'done' AND e.file_removed_at IS NULL THEN e.object_key END, p.person_id
         FROM platform.export e LEFT JOIN platform.export_person p ON p.export_id = e.id WHERE e.id = $1",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let (key, person) = found.unwrap_or_default();
    may_see(caller, person)?;
    if person.is_some() {
        caller.proved_person()?
    } else {
        caller.just_proved()?
    }
    let name = format!("harbor-{}-{}.zip", app.team.as_ref().map_or("export", |t| &t.address), Utc::now().format("%Y-%m-%d"));
    Ok(Zip { id, key: key.ok_or_else(|| Error::not_found("export"))?, name, person })
}

/// Written down before anything is handed out.
async fn fetched(app: &App, caller: &Caller, zip: &Zip) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    if let Caller::Key { id, .. } = caller {
        sqlx::query("UPDATE platform.api_key SET last_copy_at = now() WHERE id = $1").bind(id).execute(&mut *tx).await?;
    }
    audit(&mut tx, &caller.actor(), "export.fetched", ("export", zip.id), zip.person, None, None).await?;
    Ok(tx.commit().await?)
}

#[derive(Serialize, ToSchema)]
pub struct FileLink {
    /// Open it at once. It is good for a minute.
    pub url: String,
}

/// Where a browser can download the zip from.
#[utoipa::path(get, path = "/v1/exports/{id}/link", operation_id = "linkExport", tag = "Moving data", params(("id" = Uuid, Path)),
    responses((status = 200, body = FileLink), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn link(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Json<FileLink>> {
    let zip = zip(&app, &caller, id).await?;
    let Some(url) = app.files.link(&zip.key, &zip.name).await? else { return Ok(Json(FileLink { url: format!("/v1/exports/{id}/file") })) };
    fetched(&app, &caller, &zip).await?;
    Ok(Json(FileLink { url }))
}

/// The zip itself. A person needs a sign in from the last ten minutes.
#[utoipa::path(get, path = "/v1/exports/{id}/file", operation_id = "downloadExport", tag = "Moving data", params(("id" = Uuid, Path)),
    responses((status = 200, content_type = "application/zip", body = Vec<u8>), (status = 303, description = "Where the zip is"), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub async fn download(State(app): State<App>, caller: Caller, Path(id): Path<Uuid>) -> Result<Response> {
    let zip = zip(&app, &caller, id).await?;
    if let Some(url) = app.files.link(&zip.key, &zip.name).await? {
        fetched(&app, &caller, &zip).await?;
        return Ok((StatusCode::SEE_OTHER, [(header::LOCATION, url)]).into_response());
    }
    let bytes = app.files.get(&zip.key).await?.ok_or_else(|| Error::not_found("export"))?;
    fetched(&app, &caller, &zip).await?;
    let named = format!("attachment; filename=\"{}\"", zip.name);
    Ok(([(header::CONTENT_TYPE, "application/zip".to_string()), (header::CONTENT_DISPOSITION, named)], bytes).into_response())
}
