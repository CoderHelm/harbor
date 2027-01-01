//! What people at Tidewater asked for lately, what is planned, and the companies that help pay.
//! It goes through the same steps as the desk, so nothing here could not have happened.

use chrono::{DateTime, Days, NaiveDate, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::app::App;
use crate::auth::ensure_staff;
use crate::change::audit;
use crate::db::today;
use crate::demo::DESK;
use crate::error::{Error, Result};
use crate::memberships::{changes, increases, settle};

/// Adds the stories once. A second time does nothing. Without staff, nobody can have approved a price of
/// nothing, so that story is left out.
pub async fn more(app: &App, staff: bool) -> Result<()> {
    let (there,): (bool,) =
        sqlx::query_as("SELECT EXISTS (SELECT 1 FROM memberships.membership_change) OR EXISTS (SELECT 1 FROM people.company)").fetch_one(&app.pool).await?;
    if there {
        return Ok(());
    }
    let maya = if staff { Some(ensure_staff(&mut *app.pool.acquire().await?, "maya.lund@tidewater.example.com", "Maya Lund").await?) } else { None };
    // What a freeze and leaving early cost at Tidewater, since before these stories began.
    sqlx::query(
        "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by)
         SELECT gen_random_uuid(), v.item_id, v.number + 1, v.title, v.body || r.more, v.clubs, 'import', v.written_by, v.published_by
         FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id LEFT JOIN memberships.freeze_kind k ON k.item_id::text = v.body ->> 'freeze_kind'
         JOIN (VALUES ('cancel_policy', NULL, '{\"early_percent\": 50}'::jsonb),
           ('freeze_policy', 'ordinary', '{\"days_a_year\": 90, \"monthly_fee\": {\"amount_minor\": 1500, \"currency\": \"USD\"}}')) r (kind, code, more)
           ON r.kind = i.kind AND r.code IS NOT DISTINCT FROM k.code",
    )
    .execute(&app.pool)
    .await?;
    // Works out where every membership stands before anyone asks for anything.
    settle::run(app, Utc::now(), None).await?;
    companies(&app.pool).await?;
    asked(app, maya).await?;
    settle::run(app, Utc::now(), None).await?;
    twice(&app.pool).await?;
    blocked(&app.pool).await?;
    increase(&app.pool).await
}

fn who(name: &str) -> Value {
    json!({ "kind": "staff", "name": name })
}

/// Live memberships in a fixed order, so the same people have the same story every time.
async fn on_plan(db: &PgPool, plan: &str, state: &str, most: i64) -> Result<Vec<Uuid>> {
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT m.id FROM memberships.membership m JOIN catalog.plan p ON p.id = m.plan_id JOIN platform.import_record r ON r.target_id = m.id AND r.file = 'memberships'
         WHERE p.name = $1 AND m.state = $2 AND m.ends_on IS NULL AND m.starts_on < platform.today(m.club_id) - 60 ORDER BY r.source_key LIMIT $3",
    )
    .bind(plan)
    .bind(state)
    .bind(most)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

struct Ask {
    id: Uuid,
    /// How many days ago it was asked.
    ago: i64,
    by: &'static str,
    reason: &'static str,
    /// Days from the day it was asked.
    on: u64,
    change: Value,
}

/// So many days ago at the club of a membership, by the clock there, and the day it was.
async fn back(db: &PgPool, membership: Uuid, days: i64) -> Result<(DateTime<Utc>, NaiveDate)> {
    Ok(sqlx::query_as(
        "SELECT platform.moment(t.at, c.zone_moments, c.zone_offsets), t.at::date FROM memberships.membership m JOIN platform.club c ON c.id = m.club_id
         CROSS JOIN LATERAL (SELECT platform.local(now(), c.zone_moments, c.zone_offsets) - make_interval(days => $2::int) AS at) t WHERE m.id = $1",
    )
    .bind(membership)
    .bind(days)
    .fetch_one(db)
    .await?)
}

/// One that no longer fits is left out. Which ones fit depends on the day the clubs are invented.
async fn ask(app: &App, a: Ask) -> Result<()> {
    let (then, asked_on) = back(&app.pool, a.id, a.ago).await?;
    let mut body = a.change;
    let day = |n: u64| (asked_on + Days::new(n)).to_string();
    body["on"] = json!(day(a.on));
    if let Some(n) = body["until"].as_u64() {
        body["until"] = json!(day(n));
    }
    if let Some(n) = body["last_day"].as_u64() {
        body["last_day"] = json!(day(n));
    }
    body["reason"] = json!(a.reason);
    let body: changes::NewChange = serde_json::from_value(body)?;
    let mut tx = app.pool.begin().await?;
    match changes::make_at(&mut tx, &who(a.by), a.id, &body, then).await {
        Ok(_) => Ok(tx.commit().await?),
        Err(Error::Told(why)) => {
            tracing::debug!(why = why.detail, "one story was left out");
            Ok(())
        }
        Err(e) => Err(e),
    }
}

async fn asked(app: &App, approver: Option<Uuid>) -> Result<()> {
    let db = &app.pool;
    let family = on_plan(db, "Family", "active", 24).await?;
    let one = on_plan(db, "One Club", "active", 24).await?;
    let mut all: Vec<Ask> = Vec::new();
    let mut say = |id: Option<&Uuid>, ago, by, on, change, reason| {
        if let Some(id) = id {
            all.push(Ask { id: *id, ago, by, reason, on, change });
        }
    };
    let locker = |price: i64| json!({ "kind": "add_addon", "name": "Locker", "price_minor": price, "cadence": "monthly", "while_frozen": true });
    let towels = json!({ "kind": "add_addon", "name": "Towel service", "price_minor": 900, "cadence": "monthly", "while_frozen": false });
    // One member with a long story, and more ahead.
    say(family.first(), 150, "Omar Dahl", 0, locker(1500), "Wants a locker near the pool");
    say(family.first(), 121, "Maya Lund", 1, json!({ "kind": "freeze", "freeze_kind": "medical", "until": 22 }), "Knee surgery, note from the doctor seen");
    say(family.first(), 58, "Omar Dahl", 0, towels.clone(), "Asked at the desk");
    say(
        family.first(),
        34,
        "Maya Lund",
        0,
        json!({ "kind": "price", "price_minor": 24900, "price_reason": "promotion", "until": 95 }),
        "Brought two friends in the autumn campaign",
    );
    say(
        family.first(),
        2,
        "Omar Dahl",
        24,
        json!({ "kind": "freeze", "freeze_kind": "ordinary", "until": 52 }),
        "Three weeks with the grandparents and a little rest",
    );
    for (n, id) in family.iter().enumerate().skip(1) {
        let ago = 3 + (n as i64 * 7) % 40;
        match n % 6 {
            0 => say(
                Some(id),
                ago,
                "Maya Lund",
                45,
                json!({ "kind": "change_plan", "plan_id": plan(db, "One Club").await?, "keep": [holder(db, *id).await?] }),
                "The children moved to a school with a pool",
            ),
            1 => say(Some(id), ago, "Omar Dahl", 41, json!({ "kind": "cancel", "last_day": 60, "waive": true }), "Moving away in the new year"),
            2 => say(Some(id), ago, "Omar Dahl", 0, locker(1500), "Asked at the desk"),
            3 => say(Some(id), ago, "Maya Lund", 42, json!({ "kind": "freeze", "freeze_kind": "ordinary", "until": 70 }), "Working abroad for a month"),
            4 => say(
                Some(id),
                ago,
                "Maya Lund",
                0,
                json!({ "kind": "price", "price_minor": 25900, "price_reason": "staff_override" }),
                "Promised when the pool was closed",
            ),
            _ => say(Some(id), ago, "Omar Dahl", 0, towels.clone(), "Asked at the desk"),
        }
    }
    for (n, id) in one.iter().enumerate() {
        let ago = 1 + (n as i64 * 5) % 38;
        match n % 7 {
            0 => say(Some(id), ago, "Omar Dahl", 0, json!({ "kind": "cancel" }), "Found a club closer to work"),
            1 => say(Some(id), ago, "Maya Lund", 40, json!({ "kind": "freeze", "freeze_kind": "medical", "until": 75 }), "Shoulder operation"),
            2 => say(
                approver.and(Some(id)),
                ago,
                "Maya Lund",
                0,
                json!({ "kind": "price", "price_minor": 0, "price_reason": "complimentary", "approved_by": approver }),
                "Runs the masters group as a volunteer",
            ),
            3 => say(
                Some(id),
                ago,
                "Omar Dahl",
                44,
                json!({ "kind": "change_plan", "plan_id": plan(db, "All Clubs").await? }),
                "Works near the other club from next month",
            ),
            4 => say(Some(id), ago, "Omar Dahl", 0, json!({ "kind": "free_days", "until": 6 }), "The showers were cold for a week"),
            5 => say(Some(id), ago, "Maya Lund", 0, json!({ "kind": "price", "price_minor": 9900, "price_reason": "person_category" }), "Student card seen"),
            _ => {}
        }
    }
    // Oldest first, as they were asked.
    all.sort_by_key(|a| (std::cmp::Reverse(a.ago), a.id));
    for a in all {
        ask(app, a).await?;
    }
    Ok(())
}

async fn plan(db: &PgPool, name: &str) -> Result<Uuid> {
    let row: Option<(Uuid,)> = sqlx::query_as("SELECT id FROM catalog.plan WHERE name = $1").bind(name).fetch_optional(db).await?;
    row.map(|r| r.0).ok_or_else(|| Error::not_found("plan"))
}

async fn holder(db: &PgPool, membership: Uuid) -> Result<Uuid> {
    let row: Option<(Uuid,)> =
        sqlx::query_as("SELECT person_id FROM memberships.membership_person WHERE membership_id = $1 ORDER BY (role = 'holder') DESC, id LIMIT 1")
            .bind(membership)
            .fetch_optional(db)
            .await?;
    row.map(|r| r.0).ok_or_else(|| Error::not_found("holder"))
}

/// On the list of every company, and not in Harbor yet.
pub const WAITING: [&str; 3] = ["Marguerite van der Heijden", "Bo Ek", "Ignacio Larkspur"];

async fn companies(db: &PgPool) -> Result<()> {
    let today = today(&mut *db.acquire().await?, None).await?;
    let names = [
        (
            "Gannet Ferries",
            "Ines Pascoe",
            "people@gannet.example.com",
            "Half for every employee",
            "Anyone on the payroll after three months, and one family member",
            5_000,
            1,
            None,
        ),
        (
            "Saltmarsh District School",
            "Theo Brandt",
            "office@saltmarsh.example.com",
            "Teachers and staff",
            "Everyone with a school email address",
            2_500,
            0,
            Some(today + Days::new(38)),
        ),
        ("Tern & Quill Architects", "", "", "All of it", "The whole studio, for as long as they work there", 10_000, 0, None),
    ];
    let taken: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT p.id, p.first_name || ' ' || p.last_name FROM people.person p JOIN memberships.membership_person mp ON mp.person_id = p.id AND mp.role = 'holder'
         JOIN memberships.membership m ON m.id = mp.membership_id AND m.state = 'active' JOIN catalog.plan pl ON pl.id = m.plan_id AND pl.name = 'All Clubs'
         JOIN platform.import_record r ON r.target_id = m.id AND r.file = 'memberships' ORDER BY r.source_key LIMIT 36",
    )
    .fetch_all(db)
    .await?;
    let mut people = taken.into_iter();
    let actor = who("Maya Lund");
    for (name, contact, email, title, who_qualifies, part, family, ends) in names {
        let (company, agreement): (Uuid, Uuid) = (Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO people.company (id, name, contact_name, contact_email) VALUES ($1, $2, nullif($3, ''), nullif($4, ''))")
            .bind(company)
            .bind(name)
            .bind(contact)
            .bind(email)
            .execute(db)
            .await?;
        sqlx::query("INSERT INTO people.company_agreement (id, company_id, name, who_qualifies, basis_points, family_allowed, starts_on, ends_on) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)")
            .bind(agreement)
            .bind(company)
            .bind(title)
            .bind(who_qualifies)
            .bind(part)
            .bind(family)
            .bind(today - Days::new(400))
            .bind(ends)
            .execute(db)
            .await?;
        // Nine members, or as many as are left, and three people who have not joined yet.
        let mut listed: Vec<(Option<Uuid>, String)> = people.by_ref().take(9).map(|(id, name)| (Some(id), name)).collect();
        listed.extend(WAITING.map(|name| (None, name.to_string())));
        for (n, (person, called)) in listed.into_iter().enumerate() {
            let mail = person.is_none().then(|| format!("{}@example.com", called.to_lowercase().replace(' ', ".")));
            sqlx::query("INSERT INTO people.company_employee (id, company_id, person_id, name, email, number, added_on) VALUES ($1, $2, $3, $4, $5, $6, $7)")
                .bind(Uuid::now_v7())
                .bind(company)
                .bind(person)
                .bind(called)
                .bind(mail)
                .bind((n % 4 != 3).then(|| format!("{}", 1040 + n * 17)))
                .bind(today - Days::new(30 * (n as u64 + 1)))
                .execute(db)
                .await?;
            // Most of them have used it.
            if let Some(person) = person.filter(|_| n % 5 != 4) {
                let membership: Option<(Uuid,)> = sqlx::query_as(
                    "SELECT m.id FROM memberships.membership m JOIN memberships.membership_person mp ON mp.membership_id = m.id AND mp.role = 'holder' WHERE mp.person_id = $1 AND m.state = 'active' LIMIT 1",
                )
                .bind(person)
                .fetch_optional(db)
                .await?;
                if let Some((id,)) = membership {
                    let body: changes::NewChange =
                        serde_json::from_value(json!({ "kind": "start_share", "agreement_id": agreement, "reason": format!("Works for {name}") }))?;
                    let (then, _) = back(db, id, 20 - n as i64).await?;
                    let mut tx = db.begin().await?;
                    match changes::make_at(&mut tx, &actor, id, &body, then).await {
                        Ok(_) => tx.commit().await?,
                        Err(Error::Told(_)) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
        }
    }
    Ok(())
}

/// Someone who signed up again with another number, for two records to make one.
async fn twice(db: &PgPool) -> Result<()> {
    type Someone = (Uuid, String, String, Option<NaiveDate>, Option<Uuid>);
    let first: Option<Someone> = sqlx::query_as(
        "SELECT p.id, p.first_name, p.last_name, p.birth_date, p.home_club_id FROM people.person p JOIN platform.import_record r ON r.target_id = p.id AND r.file = 'people'
         JOIN people.person_contact c ON c.person_id = p.id AND c.kind = 'email' WHERE p.birth_date < platform.today(NULL) - interval '25 years' ORDER BY r.source_key OFFSET 6 LIMIT 1",
    )
    .fetch_optional(db)
    .await?;
    let Some((id, first, last, born, club)) = first else { return Ok(()) };
    let again = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO people.person (id, first_name, last_name, birth_date, home_club_id, joined_on) VALUES ($1, $2, $3, $4, $5, platform.today($5) - 12)",
    )
    .bind(again)
    .bind(&first)
    .bind(&last)
    .bind(born)
    .bind(club)
    .execute(db)
    .await?;
    // Says that this person is invented too.
    sqlx::query(
        "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
         SELECT $1, 'people', 'again', '', $2, 1, batch_id FROM platform.import_record WHERE target_id = $3 AND file = 'people' LIMIT 1",
    )
    .bind(DESK)
    .bind(again)
    .bind(id)
    .execute(db)
    .await?;
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'phone', '+1 555 010 0177', true)")
        .bind(Uuid::now_v7())
        .bind(again)
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO people.person_note (id, person_id, body, author) VALUES ($1, $2, 'Came in for a trial swim, says the old card is lost.', 'Omar Dahl')",
    )
    .bind(Uuid::now_v7())
    .bind(again)
    .execute(db)
    .await?;
    let mut db = db.acquire().await?;
    audit(&mut db, &who("Omar Dahl"), "person.created", ("person", again), Some(again), None, Some(json!({ "first_name": first, "last_name": last }))).await?;
    tracing::info!(kept = %id, again = %again, "one person has two records");
    Ok(())
}

async fn blocked(db: &PgPool) -> Result<()> {
    let people: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT p.id FROM people.person p JOIN platform.import_record r ON r.target_id = p.id AND r.file = 'people' AND r.source <> $1 WHERE p.birth_date < platform.today(NULL) - interval '20 years' ORDER BY r.source_key DESC LIMIT 2",
    )
    .bind(DESK)
    .fetch_all(db)
    .await?;
    let stories = [
        (vec!["enter", "book"], "Let three people in on one card, twice. Talk to Maya first.", Some(21)),
        (vec!["buy"], "A bounced payment from the last membership is still open.", None),
    ];
    for ((person,), (scope, reason, days)) in people.into_iter().zip(stories) {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO people.block (id, person_id, scope, reason, starts_on, ends_on, made_by) VALUES ($1, $2, $3, $4, platform.today(NULL) - 3, platform.today(NULL) + $5::int, $6)")
            .bind(id)
            .bind(person)
            .bind(scope)
            .bind(reason)
            .bind(days)
            .bind(who("Maya Lund"))
            .execute(db)
            .await?;
        let mut db = db.acquire().await?;
        audit(&mut db, &who("Maya Lund"), "block.added", ("block", id), Some(person), None, Some(json!({ "title": "Blocked", "says": reason }))).await?;
    }
    Ok(())
}

async fn increase(db: &PgPool) -> Result<()> {
    let body = increases::NewIncrease {
        plan_id: plan(db, "Family").await?,
        club_id: None,
        effective_on: today(&mut *db.acquire().await?, None).await? + Days::new(54),
        how: "percent".into(),
        amount: 400,
        own_prices: false,
        reason: "Yearly review of prices".into(),
    };
    let mut tx = db.begin().await?;
    increases::count(&mut tx, &who("Maya Lund"), &body).await?;
    tx.commit().await?;
    Ok(())
}
