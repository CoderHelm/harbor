#![allow(clippy::unwrap_used)]
//! Every number of a report against a sum worked out by hand, and against the rows behind it.

mod common;
mod town;

use chrono::{DateTime, Duration, NaiveDate, Utc};
use common::{Browser, program, with_key};
use harbor::schedule::time;
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id, today};
use uuid::Uuid;

const ALL: &[&str] = &["reports.read", "schedule.read", "memberships.read", "people.read"];

/// By the clock of the club in Denver, where a day is over last. For two hours of every night the other club is a day ahead of it.
fn ago(days: i64) -> NaiveDate {
    time::today(time::zone("America/Denver").unwrap()) - Duration::days(days)
}

fn figure<'a>(of: &'a Value, code: &str) -> &'a Value {
    of["numbers"].as_array().unwrap().iter().find(|n| n["code"] == code).unwrap_or_else(|| panic!("no {code} in {of}"))
}

fn club(report: &Value, id: Uuid) -> &Value {
    report["clubs"].as_array().unwrap().iter().find(|c| c["id"] == json!(id)).unwrap_or_else(|| panic!("no club {id} in {report}"))
}

/// A class that was, on the club's own day, with this many marked as there, as not there, cancelled late, and not marked.
async fn class(t: &Town, at_club: Uuid, days_ago: i64, places: i32, [came, missed, late, open]: [i32; 4]) -> Uuid {
    let session = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bookings.session (id, activity_id, club_id, starts_at, ends_at, on_date, capacity, state, published_at)
         SELECT $1, $2::uuid, c.id, ($4::date + time '09:00') AT TIME ZONE c.time_zone, ($4::date + time '10:00') AT TIME ZONE c.time_zone, $4, $5, 'published', now()
         FROM platform.club c WHERE c.id = $3",
    )
    .bind(session)
    .bind(&t.class)
    .bind(at_club)
    .bind(ago(days_ago))
    .bind(places)
    .execute(&t.app.pool)
    .await
    .unwrap();
    for (many, state, is_late) in [(came, "attended", false), (missed, "no_show", false), (late, "cancelled", true), (open, "booked", false)] {
        for person in t.people(many, "1990-05-06", false).await {
            sqlx::query("INSERT INTO bookings.booking (id, session_id, person_id, state, late) VALUES ($1, $2, $3, $4, $5)")
                .bind(Uuid::now_v7())
                .bind(session)
                .bind(person)
                .bind(state)
                .bind(is_late)
                .execute(&t.app.pool)
                .await
                .unwrap();
        }
    }
    session
}

async fn membership(t: &Town, at_club: Uuid, days_ago: i64) -> Uuid {
    let (person, account, membership) = (t.people(1, "1990-05-06", false).await[0], Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')")
        .bind(account)
        .bind(person)
        .bind(at_club)
        .execute(&t.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ($1, $2, $3, $4, 'active', $5)")
        .bind(membership)
        .bind(account)
        .bind(t.plan)
        .bind(at_club)
        .bind(ago(days_ago))
        .execute(&t.app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO memberships.membership_person (id, membership_id, person_id, starts_on) VALUES (gen_random_uuid(), $1, $2, $3)")
        .bind(membership)
        .bind(person)
        .bind(ago(days_ago))
        .execute(&t.app.pool)
        .await
        .unwrap();
    membership
}

/// A change made at a time on the clock of a club.
async fn change(t: &Town, membership: Uuid, number: i32, kind: &str, state: &str, made: (NaiveDate, &str, &str), details: Value) {
    let sql = format!(
        "INSERT INTO memberships.membership_change (id, membership_id, number, kind, effective_on, details, reason, state, made_by, made_at, settled_at, undone_by, undone_at)
         SELECT gen_random_uuid(), $1, $2, $3, $4, $5, 'Asked at the desk', $6, '{{}}', x.at, CASE WHEN $6 = 'done' THEN x.at END,
           CASE WHEN $6 = 'undone' THEN '{{}}'::jsonb END, CASE WHEN $6 = 'undone' THEN now() END
         FROM (SELECT ($4::date + time '{}') AT TIME ZONE '{}' AS at) x",
        made.1, made.2
    );
    sqlx::query(sqlx::AssertSqlSafe(sql)).bind(membership).bind(number).bind(kind).bind(made.0).bind(details).bind(state).execute(&t.app.pool).await.unwrap();
}

/// The clubs were in this Harbor for a long time.
async fn long_open(t: &Town) {
    t.sql("UPDATE platform.club SET created_at = now() - interval '3 years'").await.unwrap();
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_day_of_classes_adds_up(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    // Yesterday: 60 and 7 came at the first club, 5 at the second. A week before 50 and 8. A year before only the first club had a class.
    class(&t, t.club, 1, 80, [60, 3, 2, 1]).await;
    class(&t, t.club, 1, 20, [7, 0, 0, 0]).await;
    class(&t, t.other, 1, 10, [5, 1, 0, 0]).await;
    let open = class(&t, t.other, 1, 10, [0, 0, 1, 4]).await;
    class(&t, t.club, 8, 80, [50, 0, 0, 0]).await;
    class(&t, t.other, 8, 10, [8, 0, 0, 0]).await;
    class(&t, t.club, 365, 80, [40, 0, 0, 0]).await;
    // None of these count: another day, one that was called off, one that nobody published.
    class(&t, t.club, 2, 80, [9, 0, 0, 0]).await;
    let off = class(&t, t.club, 1, 80, [9, 0, 0, 0]).await;
    let plan = class(&t, t.club, 1, 80, [9, 0, 0, 0]).await;
    t.sql(&format!("UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'No coach' WHERE id = '{off}'; UPDATE bookings.session SET state = 'planned' WHERE id = '{plan}'"))
        .await
        .unwrap();
    let me = with_key(&t.app, ALL).await;
    let report = me.get(&format!("/v1/reports/overview?day={}", ago(1))).await.body;
    assert_eq!((report["day"].clone(), report["week_before"].clone(), report["year_before"].clone()), (json!(ago(1)), json!(ago(8)), json!(ago(365))));
    let all = figure(&report, "attendance");
    assert_eq!((all["value"].as_i64(), all["clubs"].as_i64()), (Some(72), Some(2)));
    assert_eq!(all["also"], json!({ "classes": 4, "places": 120, "booked": 81, "no_shows": 4, "late_cancellations": 3, "not_marked": 1 }));
    assert_eq!(all["week"], json!({ "on": ago(8), "now": 72, "before": 58, "percent": 24.1, "clubs": 2, "why": null }));
    // Only the club that had classes on both days is compared, and 40 is too few for a percentage.
    assert_eq!(all["year"], json!({ "on": ago(365), "now": 67, "before": 40, "percent": null, "clubs": 1, "why": null }));
    let second = figure(club(&report, t.other), "attendance");
    assert_eq!((second["value"].as_i64(), &second["year"]["before"], &second["year"]["why"]), (Some(5), &json!(null), &json!("before_harbor")));

    // The rows are the number, page by page, and they say which class nobody marked.
    let (mut rows, mut next) = (Vec::new(), String::new());
    loop {
        let page = me.get(&format!("/v1/reports/rows/page?number=attendance&day={}&limit=3{next}", ago(1))).await.body;
        if next.is_empty() {
            assert_eq!(page["total"], json!({ "count": 4, "exact": true, "value": 72 }));
        } else {
            assert_eq!(page["total"], json!(null));
        }
        rows.extend(page["rows"].as_array().unwrap().clone());
        match page["next"].as_str() {
            Some(after) => next = format!("&after={after}"),
            None => break,
        }
    }
    assert_eq!((rows.len(), rows.iter().map(|r| r["value"].as_i64().unwrap()).sum::<i64>()), (4, 72));
    let unmarked: Vec<_> = rows.iter().filter(|r| r["not_marked"] == true).map(id).collect();
    assert_eq!(unmarked, [open.to_string()]);
    assert_eq!(rows[0]["starts_local"].as_str().unwrap(), format!("{}T09:00", ago(1)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_came_follows_every_change_to_a_booking(pool: PgPool) {
    let t = Town::new(pool).await;
    let s = t.add(&at(1, "18:00"), json!({ "capacity": 5 })).await;
    let people = t.members(3).await;
    let mut booked = Vec::new();
    for person in &people {
        booked.push(t.made("/v1/bookings", json!({ "session_id": s["id"], "person_id": person })).await);
    }
    let counts = async || -> (i32, i32, i32, i32) {
        sqlx::query_as("SELECT taken, came, missed, cancelled_late FROM bookings.session WHERE id = $1::uuid")
            .bind(id(&s))
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
    };
    assert_eq!(counts().await, (3, 0, 0, 0));
    t.went_by(&s).await;
    let path = format!("/v1/schedule/sessions/{}/attendance", id(&s));
    let mark = |n: usize, state: &str| json!({ "marks": [{ "booking_id": booked[n]["id"], "state": state }] });
    t.made(&path, mark(0, "attended")).await;
    t.made(&path, mark(1, "attended")).await;
    t.made(&path, mark(2, "no_show")).await;
    assert_eq!(counts().await, (3, 2, 1, 0));
    t.made(&path, mark(1, "no_show")).await;
    assert_eq!(counts().await, (3, 1, 2, 0));
    let first = id(&booked[0]);
    t.sql(&format!("UPDATE bookings.booking SET state = 'cancelled', late = true WHERE id = '{first}'")).await.unwrap();
    assert_eq!(counts().await, (2, 0, 2, 1));
    // The mark for late alone counts too.
    t.sql(&format!("UPDATE bookings.booking SET late = false WHERE id = '{first}'")).await.unwrap();
    assert_eq!(counts().await, (2, 0, 2, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_count_that_is_off_is_put_right_and_said(pool: PgPool) {
    let t = Town::new(pool).await;
    let (right, wrong) = (class(&t, t.club, 1, 10, [3, 1, 0, 0]).await, class(&t, t.club, 1, 10, [4, 0, 1, 0]).await);
    let now = Utc::now();
    assert_eq!(harbor::reports::mend(&program(&t.app).await, now).await.unwrap(), 0);
    t.sql(&format!("UPDATE bookings.session SET came = 9, cancelled_late = 0 WHERE id = '{wrong}'")).await.unwrap();
    assert_eq!(harbor::reports::mend(&program(&t.app).await, now).await.unwrap(), 1);
    let sums: Vec<(Uuid, i32, i32, i32)> =
        sqlx::query_as("SELECT id, came, missed, cancelled_late FROM bookings.session ORDER BY id").fetch_all(&t.app.pool).await.unwrap();
    assert_eq!(sums, [(right, 3, 1, 0), (wrong, 4, 0, 1)]);
    let log = t.get("/v1/audit-log").await;
    let said = log["entries"].as_array().unwrap().iter().find(|e| e["action"] == "session.counted_again").unwrap();
    assert_eq!((said["before"]["came"].as_i64(), said["after"]["came"].as_i64()), (Some(9), Some(4)));
    assert_eq!(harbor::reports::mend(&program(&t.app).await, now).await.unwrap(), 0);
    // An older day has its turn within 400 hours, and the days that pass meanwhile.
    let old = class(&t, t.club, 200, 10, [2, 0, 0, 0]).await;
    t.sql(&format!("UPDATE bookings.session SET came = 1 WHERE id = '{old}'")).await.unwrap();
    let mut mended = 0;
    for hour in 0..420 {
        mended += harbor::reports::mend(&program(&t.app).await, now + Duration::hours(hour)).await.unwrap();
    }
    assert_eq!(mended, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_joined_counts_where_it_began(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    // One long ago at each, so that both clubs have a past.
    membership(&t, t.club, 900).await;
    membership(&t, t.other, 100).await;
    for _ in 0..3 {
        membership(&t, t.club, 1).await;
    }
    membership(&t, t.club, 8).await;
    let moved = membership(&t, t.other, 1).await;
    change(&t, moved, 1, "transfer_club", "done", (ago(0), "00:00", "America/Denver"), json!({ "what": "transfer_club", "from_club": t.club })).await;
    let back = membership(&t, t.club, 1).await;
    t.sql(&format!("UPDATE memberships.membership SET state = 'ended', ends_on = starts_on, void_from = starts_on WHERE id = '{back}'")).await.unwrap();

    // How it came, who sold it, and its price without the first cheap month and without a rise that lies ahead.
    t.sql(&format!(
        "INSERT INTO memberships.membership_start (membership_id, how, life, reason, made_by) VALUES ('{moved}', 'joined', '{{}}', 'Asked at the desk', '{{\"kind\": \"staff\", \"name\": \"Kai Lund\"}}');
         INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, for_a_while, starts_on, ends_on) VALUES
           (gen_random_uuid(), '{moved}', 100, 'USD', 'promotion', true, '{0}', '{1}'), (gen_random_uuid(), '{moved}', 8900, 'USD', 'list_price', false, '{0}', '{1}'),
           (gen_random_uuid(), '{moved}', 9900, 'USD', 'list_price', false, '{2}', NULL)",
        ago(1),
        ago(-30),
        ago(-31)
    ))
    .await
    .unwrap();
    let me = with_key(&t.app, ALL).await;
    let report = me.get(&format!("/v1/reports/overview?day={}", ago(1))).await.body;
    let all = figure(&report, "joined");
    assert_eq!((all["value"].as_i64(), all["week"]["before"].as_i64(), all["week"]["clubs"].as_i64()), (Some(4), Some(1), Some(2)));
    // The second club had nobody a year ago. It is left out, and not counted as nothing.
    assert_eq!((all["year"]["before"].as_i64(), all["year"]["clubs"].as_i64()), (Some(0), Some(1)));
    assert_eq!(figure(club(&report, t.club), "joined")["value"], 4, "the one that moved began here");
    assert_eq!(figure(club(&report, t.other), "joined")["value"], 0);
    let rows = me.get(&format!("/v1/reports/rows/page?number=joined&day={}&scope=club:{}", ago(1), t.club)).await.body;
    assert_eq!(rows["total"], json!({ "count": 4, "exact": true, "value": 4 }));
    let sold = rows["rows"].as_array().unwrap().iter().find(|r| r["id"] == json!(moved)).unwrap();
    assert_eq!((&sold["price_minor"], &sold["currency"], &sold["every"]), (&json!(8900), &json!("USD"), &json!("monthly")));
    assert_eq!((&sold["sold_by"], &sold["came_by"], &sold["starts_on"]), (&json!("Kai Lund"), &json!("staff"), &json!(ago(1))));
    assert!(rows["rows"].as_array().unwrap().iter().all(|r| r["plan"] == "One Club" && r["name"] == "Ada Moss 1"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_cancellation_counts_on_the_day_of_the_club(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    let (a, b, c, d, e) = (
        membership(&t, t.club, 500).await,
        membership(&t, t.other, 500).await,
        membership(&t, t.club, 500).await,
        membership(&t, t.club, 500).await,
        membership(&t, t.other, 500).await,
    );
    let (new_york, denver) = ("America/New_York", "America/Denver");
    // A minute before midnight in New York, and the same minute in Denver, where it is another moment.
    change(&t, a, 1, "cancel", "scheduled", (ago(2), "23:59", new_york), json!({})).await;
    change(&t, b, 1, "cancel", "scheduled", (ago(2), "23:59", denver), json!({})).await;
    // Asked, taken back and asked again on one day is one. Taken back for good stays counted and is said.
    change(&t, c, 1, "cancel", "undone", (ago(2), "09:00", new_york), json!({})).await;
    change(&t, c, 2, "buy_out", "scheduled", (ago(2), "10:00", new_york), json!({})).await;
    change(&t, d, 1, "cool_off", "undone", (ago(2), "00:00", new_york), json!({})).await;
    // A freeze is not leaving.
    change(&t, e, 1, "freeze", "scheduled", (ago(2), "10:00", denver), json!({})).await;
    let me = with_key(&t.app, ALL).await;
    for (day, all, here, there) in [(3, 0, 0, 0), (2, 4, 3, 1), (1, 0, 0, 0)] {
        let report = me.get(&format!("/v1/reports/overview?day={}", ago(day))).await.body;
        let values = [figure(&report, "cancelled"), figure(club(&report, t.club), "cancelled"), figure(club(&report, t.other), "cancelled")];
        assert_eq!(values.map(|f| f["value"].as_i64().unwrap()), [all, here, there], "{day} days ago");
        let rows = me.get(&format!("/v1/reports/rows/page?number=cancelled&day={}", ago(day))).await.body;
        assert_eq!((rows["total"]["value"].as_i64(), rows["rows"].as_array().unwrap().len() as i64), (Some(all), all));
        if day == 2 {
            assert_eq!(values[0]["also"]["taken_back"], 1);
            let back: Vec<_> = rows["rows"].as_array().unwrap().iter().filter(|r| r["taken_back"] == true).map(id).collect();
            assert_eq!(back, [d.to_string()]);
        }
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_closed_day_is_said_and_not_compared(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    membership(&t, t.club, 900).await;
    for n in [1, 8, 365] {
        membership(&t, t.club, n).await;
        class(&t, t.club, n, 10, [4, 0, 0, 0]).await;
    }
    let every = json!(["mon", "tue", "wed", "thu", "fri", "sat", "sun"]);
    let body = json!({ "name": "Tidewater Harbour", "clubs": [t.club], "hours": [{ "days": every, "opens": "06:00", "closes": "22:00" }],
        "other_days": [{ "on": ago(8), "closed": true, "why": "Holiday" }, { "on": ago(365), "opens": "08:00", "closes": "12:00" }] });
    let item = Uuid::now_v7();
    t.sql(&format!(
        "INSERT INTO catalog.item (id, kind) VALUES ('{item}', 'club_details');
         INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by)
           VALUES (gen_random_uuid(), '{item}', 1, 'Tidewater Harbour', '{body}', ARRAY['{}']::uuid[], 'import', '[]', '{{}}')",
        t.club
    ))
    .await
    .unwrap();
    let me = with_key(&t.app, ALL).await;
    let report = me.get(&format!("/v1/reports/overview?day={}", ago(1))).await.body;
    for code in ["joined", "attendance"] {
        let here = figure(club(&report, t.club), code);
        assert_eq!((&here["week"]["before"], &here["week"]["why"]), (&json!(null), &json!("closed_then")), "{code}");
        assert_eq!((here["year"]["before"].is_null(), &here["year"]["why"]), (false, &json!(null)), "{code}: open for half a day is open");
    }
    let shut = me.get(&format!("/v1/reports/overview?day={}&scope=club:{}", ago(8), t.club)).await.body;
    assert_eq!(figure(&shut, "joined")["week"]["why"], "closed");
    // Hours that leave a weekday out say that it is closed on it.
    let day = ago(8).format("%a").to_string().to_lowercase();
    let days: Vec<_> = every.as_array().unwrap().iter().filter(|d| **d != json!(day)).collect();
    let body = json!({ "hours": [{ "days": days, "opens": "06:00", "closes": "22:00" }] });
    t.sql(&format!(
        "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by)
           VALUES (gen_random_uuid(), '{item}', 2, 'Tidewater Harbour', '{body}', ARRAY['{}']::uuid[], 'import', '[]', '{{}}')",
        t.club
    ))
    .await
    .unwrap();
    let report = me.get(&format!("/v1/reports/overview?day={}", ago(1))).await.body;
    assert_eq!(figure(club(&report, t.club), "joined")["week"]["why"], "closed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_never_so_in_a_year_is_unusual(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    for week in 0..30 {
        // Between four and six came each week, and twelve yesterday.
        let came = if week == 0 { 12 } else { 4 + week % 3 };
        class(&t, t.club, 1 + 7 * i64::from(week), 20, [came, 0, 0, 0]).await;
    }
    for week in 0..20 {
        let came = if week == 0 { 12 } else { 4 };
        class(&t, t.other, 1 + 7 * i64::from(week), 20, [came, 0, 0, 0]).await;
    }
    let me = with_key(&t.app, ALL).await;
    // All of them together, and the first club. The second has less than half a year, which says nothing.
    let marked = me.get(&format!("/v1/reports/unusual?day={}", ago(1))).await.body;
    assert_eq!(marked, json!([{ "code": "attendance", "club_id": null, "unusual": "high" }, { "code": "attendance", "club_id": t.club, "unusual": "high" }]));
    assert_eq!(me.get(&format!("/v1/reports/unusual?day={}", ago(8))).await.body, json!([]));
    assert_eq!(me.get(&format!("/v1/reports/unusual?day={}&scope=club:{}", ago(1), t.other)).await.body, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn everyone_sees_the_numbers_of_their_own_clubs(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    class(&t, t.club, 1, 10, [3, 0, 0, 0]).await;
    class(&t, t.other, 1, 10, [5, 0, 0, 0]).await;
    membership(&t, t.club, 1).await;
    membership(&t, t.other, 1).await;
    for (role, rights) in
        [("Classes", vec!["reports.read", "schedule.read"]), ("Members", vec!["reports.read", "memberships.read"]), ("People", vec!["people.read"])]
    {
        sqlx::query("INSERT INTO platform.role (id, name, permissions) VALUES (gen_random_uuid(), $1, $2)")
            .bind(role)
            .bind(rights)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    let here = Some(vec![t.club]);
    let day = ago(1);
    let codes = |r: &Value| r["numbers"].as_array().unwrap().iter().map(|n| n["code"].as_str().unwrap().to_string()).collect::<Vec<_>>();

    // Whoever comes first is the administrator, and may see everything.
    Browser::staff(&t.app, "grace@example.com", &[]).await;
    let one = Browser::staff(&t.app, "ada@example.com", &[("Classes", here.clone())]).await;
    let report = one.get(&format!("/v1/reports/overview?day={day}")).await.body;
    assert_eq!(
        (codes(&report), report["clubs"].as_array().unwrap().len(), figure(&report, "attendance")["value"].as_i64()),
        (vec!["attendance".into()], 1, Some(3))
    );
    // Another club is answered like one that is not there.
    let other = one.get(&format!("/v1/reports/overview?scope=club:{}", t.other)).await;
    let nowhere = one.get(&format!("/v1/reports/overview?scope=club:{}", Uuid::now_v7())).await;
    assert_eq!((other.status.as_u16(), &other.body), (422, &nowhere.body));
    assert_eq!(other.body["field"], "scope");
    assert_eq!(one.get(&format!("/v1/reports/rows/page?number=joined&day={day}")).await.status, 403);

    // Members at every club, classes at one: each number counts its own clubs and says how many.
    let both = Browser::staff(&t.app, "ben@example.com", &[("Classes", here.clone()), ("Members", None)]).await;
    let report = both.get(&format!("/v1/reports/overview?day={day}")).await.body;
    assert_eq!((figure(&report, "joined")["clubs"].as_i64(), figure(&report, "attendance")["clubs"].as_i64()), (Some(2), Some(1)));
    assert_eq!((figure(&report, "joined")["value"].as_i64(), figure(&report, "attendance")["value"].as_i64()), (Some(2), Some(3)));
    assert_eq!(codes(club(&report, t.other)), ["joined", "cancelled"]);
    // Names take the right to see people as well, at that club.
    assert_eq!(both.get(&format!("/v1/reports/rows/page?number=joined&day={day}")).await.status, 403);
    let names = Browser::staff(&t.app, "cam@example.com", &[("Members", None), ("People", here)]).await;
    let rows = names.get(&format!("/v1/reports/rows/page?number=joined&day={day}")).await.body;
    assert_eq!((rows["rows"].as_array().unwrap().len(), rows["rows"][0]["club_id"].clone()), (1, json!(t.club)));
    let numbers = names.get("/v1/reports").await.body;
    assert_eq!(numbers.as_array().unwrap().iter().map(|n| n["code"].as_str().unwrap()).collect::<Vec<_>>(), ["joined", "cancelled"]);
    assert!(numbers[0]["about"].as_str().unwrap().len() > 20 && numbers[0].get("counted").is_none());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_report_can_be_asked_for_a_region(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    let (outer, inner, empty) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    for (region, name, inside) in [(outer, "Coast", None), (inner, "East", Some(outer)), (empty, "Nothing yet", None)] {
        sqlx::query("INSERT INTO platform.region (id, name, inside) VALUES ($1, $2, $3)")
            .bind(region)
            .bind(name)
            .bind(inside)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO platform.club_region (club_id, region_id) VALUES ($1, $2)").bind(t.club).bind(inner).execute(&t.app.pool).await.unwrap();
    for at in [t.club, t.other] {
        class(&t, at, 1, 10, [3, 0, 0, 0]).await;
        membership(&t, at, 1).await;
    }
    let me = with_key(&t.app, ALL).await;
    let day = ago(1);
    for path in [
        format!("overview?day={day}"),
        format!("unusual?day={day}"),
        "attendance?by=club&days=7".into(),
        "members?by=club".into(),
        "coaches?by=club&days=7".into(),
        "staying?".into(),
        format!("rows/page?number=joined&day={day}"),
    ] {
        let ask = async |scope: String| {
            let mut r = me.get(&format!("/v1/reports/{path}&scope={scope}")).await;
            // The moment it was read is another one each time.
            r.body.as_object_mut().map(|b| b.remove("as_of"));
            r
        };
        let here = ask(format!("club:{}", t.club)).await;
        assert_eq!(here.status, 200, "{path}: {}", here.body);
        // The club lies in the inner region, and so in the outer one.
        for region in [inner, outer] {
            assert_eq!(ask(format!("region:{region}")).await.body, here.body, "{path}");
        }
        let nobody = ask(format!("region:{empty}")).await;
        assert_eq!((nobody.status.as_u16(), &nobody.body["field"]), (422, &json!("scope")), "{path}");
    }
    let whole = me.get(&format!("/v1/reports/overview?day={day}")).await.body;
    assert_eq!(whole["clubs"].as_array().unwrap().len(), 2, "without a region there is more than the club in it");
    // Whoever comes first is the administrator.
    Browser::staff(&t.app, "grace@example.com", &[]).await;
    sqlx::query("INSERT INTO platform.role (id, name, permissions) VALUES (gen_random_uuid(), 'Reads', $1)").bind(ALL).execute(&t.app.pool).await.unwrap();
    let elsewhere = Browser::staff(&t.app, "ada@example.com", &[("Reads", Some(vec![t.other]))]).await;
    assert_eq!(elsewhere.get(&format!("/v1/reports/overview?scope=region:{outer}")).await.status, 422);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_day_that_is_not_over_is_not_compared(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    class(&t, t.other, 0, 10, [3, 0, 0, 0]).await;
    class(&t, t.other, 7, 10, [3, 0, 0, 0]).await;
    let me = with_key(&t.app, ALL).await;
    let report = me.get(&format!("/v1/reports/overview?day={}", ago(0))).await.body;
    let here = club(&report, t.other);
    assert_eq!((&here["day_over"], &figure(here, "attendance")["week"]["why"]), (&json!(false), &json!("day_not_over")));
    // Without a day it is the last one that is over at every club.
    let report = me.get("/v1/reports/overview").await.body;
    assert!(report["clubs"].as_array().unwrap().iter().all(|c| c["day_over"] == true), "{report}");
    for (asked, field) in [("day=2999-01-01", "day"), ("day=0001-01-01", "day"), ("year=leap", "year"), ("scope=region:x", "scope"), ("scope=club:x", "scope")]
    {
        let r = me.get(&format!("/v1/reports/overview?{asked}")).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some(field)), "{asked}");
    }
    let same_date = me.get("/v1/reports/overview?day=2026-03-01&year=date").await.body;
    assert_eq!(same_date["year_before"], "2025-03-01");
    for asked in ["number=nothing&day=2026-03-01", "number=joined&day=2026-03-01&after=x"] {
        assert_eq!(me.get(&format!("/v1/reports/rows/page?{asked}")).await.status, 422, "{asked}");
    }
}

type Sums = Vec<(String, NaiveDate, String, i64, Vec<i64>)>;

/// Everything that is kept, for each club and split by class and hour.
async fn sums(t: &Town) -> Sums {
    sqlx::query_as(
        "SELECT number, on_date, club_id::text, value, things || parts FROM platform.report_day
         UNION ALL SELECT split, on_date, key, value, parts FROM platform.report_day_split ORDER BY 1, 2, 3",
    )
    .fetch_all(&t.app.pool)
    .await
    .unwrap()
}

/// Counts what is due at a moment, and then everything from nothing. Answers both.
async fn kept_and_counted(t: &Town, now: DateTime<Utc>) -> (Sums, Sums) {
    assert_eq!(harbor::reports::keep(&program(&t.app).await, now).await.unwrap(), 0);
    let kept = sums(t).await;
    t.sql("DELETE FROM platform.report_day; DELETE FROM platform.report_day_split").await.unwrap();
    harbor::reports::keep(&program(&t.app).await, now).await.unwrap();
    (kept, sums(t).await)
}

/// Holds what is kept against sums made from nothing. Answers whether something is other than before.
async fn keeps_up(t: &Town, before: &mut Sums) -> bool {
    let (kept, counted) = kept_and_counted(t, Utc::now()).await;
    assert!(kept == counted, "a change was not seen");
    let other = kept != *before;
    *before = kept;
    other
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_kept_sum_follows_every_change(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    let session = class(&t, t.club, 15, 10, [3, 1, 0, 1]).await;
    let held = membership(&t, t.club, 40).await;
    let mut was = vec![];
    assert!(keeps_up(&t, &mut was).await);
    assert!(!keeps_up(&t, &mut was).await);
    let changes = [
        ("somebody is marked later", format!("UPDATE bookings.booking SET state = 'attended' WHERE session_id = '{session}' AND state = 'booked'")),
        ("the class has more places", format!("UPDATE bookings.session SET capacity = capacity + 5 WHERE id = '{session}'")),
        ("it began at another hour", format!("UPDATE bookings.session SET starts_at = starts_at - interval '2 hours' WHERE id = '{session}'")),
        ("the class moves to another day", format!("UPDATE bookings.session SET on_date = on_date - 7 WHERE id = '{session}'")),
        ("the class was at the other club", format!("UPDATE bookings.session SET club_id = '{}' WHERE id = '{session}'", t.other)),
        ("the class is called off", format!("UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'The room is closed' WHERE id = '{session}'")),
        ("a membership began earlier", format!("UPDATE memberships.membership SET starts_on = starts_on - 3 WHERE id = '{held}'")),
        ("the club has another clock", format!("UPDATE platform.club SET time_zone = 'Pacific/Auckland' WHERE id = '{}'", t.club)),
    ];
    // Late in the evening in New York, which is the next day in Auckland.
    change(&t, held, 1, "cancel", "done", (ago(20), "23:30", "America/New_York"), json!({})).await;
    assert!(keeps_up(&t, &mut was).await, "somebody cancels");
    for (what, sql) in changes {
        t.sql(&sql).await.unwrap();
        assert!(keeps_up(&t, &mut was).await, "{what}");
    }
    t.sql(&format!("UPDATE memberships.membership SET club_id = '{}' WHERE id = '{held}'", t.other)).await.unwrap();
    assert!(keeps_up(&t, &mut was).await, "it moves");
    change(&t, held, 2, "transfer_club", "done", (ago(5), "12:00", "America/Denver"), json!({ "what": "transfer_club", "from_club": t.club })).await;
    assert!(keeps_up(&t, &mut was).await, "and counts where it began");
    t.sql(&format!("UPDATE memberships.membership SET void_from = starts_on, state = 'ended', ends_on = starts_on WHERE id = '{held}'")).await.unwrap();
    assert!(keeps_up(&t, &mut was).await, "it is taken back");
    // This test sees it when nobody says that something changed.
    t.sql(&format!(
        "ALTER TABLE memberships.membership DISABLE TRIGGER report_changed; UPDATE memberships.membership SET void_from = NULL WHERE id = '{held}'"
    ))
    .await
    .unwrap();
    // One older day is counted once more in every hour, and would be put right. So this is an hour whose day is before all of these.
    let mut now = Utc::now();
    while harbor::reports::once_more(now) > ago(60) {
        now += Duration::hours(1);
    }
    let (kept, counted) = kept_and_counted(&t, now).await;
    assert_ne!(kept, counted);
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM platform.report_day_changed").fetch_one(&t.app.pool).await.unwrap(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn unusual_says_the_same_with_and_without_kept_sums(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    let mut classes = vec![];
    for week in 0..30 {
        classes.push(class(&t, t.club, 8 + 7 * i64::from(week), 20, [if week == 0 { 12 } else { 4 + week % 3 }, 0, 0, 0]).await);
    }
    let me = with_key(&t.app, ALL).await;
    let ask = async || me.get(&format!("/v1/reports/unusual?day={}&scope=club:{}", ago(8), t.club)).await.body;
    let counted = ask().await;
    assert_eq!(counted, json!([{ "code": "attendance", "club_id": null, "unusual": "high" }, { "code": "attendance", "club_id": t.club, "unusual": "high" }]));
    harbor::reports::keep(&program(&t.app).await, Utc::now()).await.unwrap();
    assert_eq!(ask().await, counted);
    // It reads what is kept: a sum put wrong by hand is believed until its turn comes, and then it is put right.
    t.sql(&format!("UPDATE platform.report_day SET value = 5 WHERE number = 'attendance' AND on_date = '{}'", ago(8))).await.unwrap();
    assert_eq!(ask().await, json!([]));
    let mut wrong = 0;
    for hour in 0..800 {
        wrong += harbor::reports::keep(&program(&t.app).await, Utc::now() + Duration::hours(hour)).await.unwrap();
    }
    assert!(wrong > 0);
    assert_eq!(ask().await, counted);
    // A change counts at once, not only after the next hour.
    t.sql(&format!(
        "UPDATE bookings.booking SET state = 'no_show' WHERE session_id = '{}' AND id IN (SELECT id FROM bookings.booking WHERE session_id = '{}' LIMIT 4)",
        classes[0], classes[0]
    ))
    .await
    .unwrap();
    assert_eq!(ask().await, json!([]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn attendance_adds_up_however_it_is_split(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    // A week with three classes. The first and the last had one on the same weekday a week before, the second had none.
    let first = class(&t, t.club, 1, 10, [6, 1, 1, 0]).await;
    let second = class(&t, t.club, 3, 10, [5, 0, 0, 0]).await;
    class(&t, t.other, 1, 20, [3, 0, 0, 0]).await;
    class(&t, t.club, 8, 10, [4, 0, 0, 0]).await;
    class(&t, t.other, 8, 10, [2, 0, 0, 0]).await;
    // Outside of both.
    class(&t, t.club, 15, 10, [9, 0, 0, 0]).await;
    let off = class(&t, t.club, 2, 10, [9, 0, 0, 0]).await;
    t.sql(&format!("UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'No coach' WHERE id = '{off}'; UPDATE bookings.session SET space_id = '{}' WHERE id = '{first}'", t.room))
        .await
        .unwrap();
    // The first is led by one with help of another. In the second somebody stood in for the one who was to lead.
    for (session, coach, role, removed) in
        [(first, 0, "lead", "NULL"), (first, 1, "assistant", "NULL"), (second, 0, "lead", "now()"), (second, 1, "cover", "NULL")]
    {
        t.sql(&format!(
            "INSERT INTO bookings.session_staff (id, session_id, instructor_id, role, removed_at) VALUES (gen_random_uuid(), '{session}', '{}', '{role}', {removed})",
            t.coaches[coach]
        ))
        .await
        .unwrap();
    }
    let me = with_key(&t.app, &["reports.read", "schedule.read", "schedule.write"]).await;
    let span = format!("from={}&to={}", ago(7), ago(1));
    let ask = async |more: &str| me.get(&format!("/v1/reports/attendance?{span}{more}")).await.body;
    let report = ask("").await;
    assert_eq!((&report["before_from"], &report["before_to"]), (&json!(ago(14)), &json!(ago(8))));
    assert_eq!((report["clubs"].as_i64(), report["clubs_compared"].as_i64()), (Some(2), Some(2)));
    let total = json!({ "classes": 3, "places": 40, "booked": 15, "came": 14, "no_shows": 1, "late_cancellations": 1, "not_marked": 0, "now": 9, "before": 6, "percent": null });
    assert_eq!(report["total"], total);
    let days = report["days"].as_array().unwrap();
    assert_eq!((days.len(), &days[6]), (7, &json!({ "day": ago(1), "came": 9, "now": 9, "before": 6 })));
    assert_eq!(days[4], json!({ "day": ago(3), "came": 5, "now": 0, "before": null }));

    // Each way to split it adds up to the whole, and each row is made of the classes behind it.
    for by in ["class", "coach", "room", "hour", "weekday", "club"] {
        let split = ask(&format!("&by={by}")).await;
        assert_eq!(split["total"], total, "{by}");
        let rows = split["rows"].as_array().unwrap();
        assert_eq!(split["found"].as_i64(), Some(rows.len() as i64));
        for what in ["classes", "places", "booked", "came", "no_shows", "late_cancellations", "not_marked", "now"] {
            assert_eq!(rows.iter().map(|r| r["sums"][what].as_i64().unwrap()).sum::<i64>(), total[what].as_i64().unwrap(), "{what} by {by}");
        }
        for r in rows {
            let behind = me.get(&format!("/v1/reports/rows/page?number=attendance&from={}&day={}&by={by}&key={}", ago(7), ago(1), id(r))).await.body;
            assert_eq!((&behind["total"]["count"], &behind["total"]["value"]), (&r["sums"]["classes"], &r["sums"]["came"]), "{by} {}", r["name"]);
            assert_eq!(behind["rows"].as_array().unwrap().len() as i64, r["sums"]["classes"].as_i64().unwrap());
        }
    }
    let named = |r: &Value| {
        r["rows"].as_array().unwrap().iter().map(|r| (r["name"].as_str().unwrap().to_string(), r["sums"]["came"].as_i64().unwrap())).collect::<Vec<_>>()
    };
    let coaches = named(&ask("&by=coach").await);
    let mut sorted = coaches.clone();
    sorted.sort_by_key(|(name, _)| name.to_lowercase());
    assert_eq!(coaches, sorted, "coaches stand by name");
    assert_eq!(coaches.iter().find(|(name, _)| name == "No coach").unwrap().1, 3);
    assert_eq!(named(&ask("&by=hour").await), [("09:00".to_string(), 14)]);
    assert_eq!(named(&ask("&by=room").await), [("No room".to_string(), 8), ("Studio 1".to_string(), 6)]);
    assert_eq!(named(&ask("&by=room&sort=-fill").await)[0].0, "Studio 1");
    assert_eq!(named(&ask("&by=room&search=studio").await), [("Studio 1".to_string(), 6)]);
    let one = ask(&format!("&by=club&scope=club:{}", t.other)).await;
    assert_eq!((one["total"]["came"].as_i64(), one["clubs"].as_i64(), &one["rows"][0]["id"]), (Some(3), Some(1), &json!(t.other)));
    let same = me.get(&format!("/v1/reports/attendance?days=7&to={}", ago(1))).await.body;
    assert_eq!((&same["from"], &same["total"]), (&json!(ago(7)), &total));
    // The same from kept sums, where only the last days are counted.
    let without = |mut r: Value| {
        r.as_object_mut().unwrap().remove("as_of");
        r
    };
    let mut counted = vec![];
    for by in ["class", "coach", "room", "hour", "weekday", "club"] {
        counted.push((by, without(ask(&format!("&by={by}")).await)));
    }
    let of_one = without(ask(&format!("&scope=club:{}", t.club)).await);
    harbor::reports::keep(&program(&t.app).await, Utc::now()).await.unwrap();
    for (by, counted) in &counted {
        assert_eq!(without(ask(&format!("&by={by}")).await), *counted, "{by} from kept sums");
    }
    assert_eq!(without(ask(&format!("&scope=club:{}", t.club)).await), of_one);
    // They are really read: one that is put wrong shows, in the split it belongs to and nowhere else, and a new club, which had nothing then, does not undo them.
    let wrong = async |sql: String| t.sql(&sql).await.unwrap();
    wrong(format!("UPDATE platform.report_day_split SET value = value + 100 WHERE split = 'class' AND on_date = '{}'", ago(3))).await;
    for (by, counted) in &counted {
        assert_eq!(without(ask(&format!("&by={by}")).await) == *counted, *by != "class", "{by}");
    }
    wrong(format!("UPDATE platform.report_day SET value = value + 100 WHERE number = 'attendance' AND on_date = '{}'", ago(3))).await;
    assert_eq!(ask("&by=club").await["total"]["came"], 114);
    wrong(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater East', 'America/New_York', 'USD', 'US')"
            .into(),
    )
    .await;
    let more = ask("&by=club").await;
    assert_eq!((&more["total"]["came"], &more["clubs"]), (&json!(114), &json!(3)));
    // Too many to read one by one: what has a sum is answered, and the others say what to do.
    wrong(format!("UPDATE platform.report_day SET parts[1] = 500000 WHERE number = 'attendance' AND on_date = '{}'", ago(3))).await;
    // It is said beforehand, with every split that can be shown.
    let limits = ask("&by=club").await["limits"].as_array().unwrap().clone();
    assert_eq!(limits.iter().map(|l| l["by"].as_str().unwrap()).collect::<Vec<_>>(), ["coach", "room"], "{limits:?}");
    assert!(limits.iter().all(|l| (1..364).contains(&l["days"].as_i64().unwrap())), "{limits:?}");
    for (by, status) in [("class", 200), ("hour", 200), ("weekday", 200), ("club", 200), ("room", 422), ("coach", 422)] {
        assert_eq!(me.get(&format!("/v1/reports/attendance?{span}&by={by}")).await.status, status, "{by}");
    }
    t.sql("DELETE FROM platform.report_day; DELETE FROM platform.report_day_split").await.unwrap();
    let year = ask("&against=year").await;
    assert_eq!((&year["before_to"], &year["total"]["before"], year["clubs_compared"].as_i64()), (&json!(ago(365)), &json!(null), Some(0)));

    for (asked, field) in [
        (format!("to={}", ago(0)), "to"),
        (format!("from={}&to={}", ago(1), ago(2)), "from"),
        (format!("from={}&to={}", ago(400), ago(1)), "from"),
        ("days=0".into(), "days"),
        ("by=mood".into(), "by"),
        ("sort=mood".into(), "sort"),
        ("against=never".into(), "against"),
        ("scope=region:x".into(), "scope"),
    ] {
        let r = me.get(&format!("/v1/reports/attendance?{asked}")).await;
        assert_eq!((r.status.as_u16(), r.body["field"].as_str()), (422, Some(field)), "{asked}");
    }

    // What is said about one coach takes the right to change the schedule, at each club.
    let reads = with_key(&t.app, &["reports.read", "schedule.read"]).await;
    assert_eq!(reads.get("/v1/reports/attendance").await.status, 200);
    assert_eq!(reads.get("/v1/reports/attendance?by=coach").await.status, 403);
    let behind = format!("/v1/reports/rows/page?number=attendance&from={}&day={}&by=coach&key={}", ago(7), ago(1), t.coaches[0]);
    assert_eq!(reads.get(&behind).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_few_who_can_be_compared_do_not_stand_for_all(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    class(&t, t.club, 1, 10, [5, 0, 0, 0]).await;
    class(&t, t.club, 8, 10, [4, 0, 0, 0]).await;
    let me = with_key(&t.app, &["reports.read", "schedule.read"]).await;
    let ask = async || me.get(&format!("/v1/reports/attendance?by=club&from={}&to={}", ago(7), ago(1))).await.body;
    class(&t, t.other, 2, 10, [5, 0, 0, 0]).await;
    let half = ask().await;
    assert_eq!((&half["total"]["came"], &half["total"]["now"], &half["total"]["before"]), (&json!(10), &json!(5), &json!(4)));
    class(&t, t.other, 2, 10, [1, 0, 0, 0]).await;
    let less = ask().await;
    assert_eq!((&less["total"]["came"], &less["total"]["now"], &less["total"]["before"]), (&json!(11), &json!(5), &Value::Null));
    // The club that can be compared still is, and so is its day.
    let row = less["rows"].as_array().unwrap().iter().find(|r| r["id"] == json!(t.club)).unwrap();
    assert_eq!((&row["sums"]["before"], &less["days"][6]["before"]), (&json!(4), &json!(4)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_year_of_many_clubs_waits_for_its_sums_and_says_so(pool: PgPool) {
    let t = Town::new(pool).await;
    // With the year before, 22 clubs are 16,016 days, which nobody waits for while they are counted.
    t.sql(
        "INSERT INTO platform.club (id, name, time_zone, currency, country)
         SELECT gen_random_uuid(), 'Tidewater Pier ' || n, 'America/New_York', 'USD', 'US' FROM generate_series(1, 20) n",
    )
    .await
    .unwrap();
    long_open(&t).await;
    class(&t, t.club, 10, 10, [5, 0, 0, 0]).await;
    let me = with_key(&t.app, &["reports.read", "schedule.read"]).await;
    let ask = async |more: &str| {
        let r = me.get(&format!("/v1/reports/attendance?{more}")).await;
        (r.status.as_u16(), r.body)
    };
    let (status, said) = ask("days=364").await;
    assert_eq!((status, &said["field"]), (422, &json!("sums")), "{said}");
    assert!(said["detail"].as_str().unwrap().contains("Look again in an hour"), "{said}");
    // What it offers instead is there at once.
    for less in ["days=28".to_string(), format!("days=364&scope=club:{}", t.club)] {
        let (status, said) = ask(&less).await;
        assert_eq!((status, &said["total"]["came"]), (200, &json!(5)), "{less}: {said}");
    }
    harbor::reports::keep(&program(&t.app).await, Utc::now()).await.unwrap();
    let (status, said) = ask("days=364").await;
    assert_eq!((status, &said["total"]["came"]), (200, &json!(5)), "{said}");
}

/// A membership that began on a day and, with `ended`, had its last day on another.
async fn held(t: &Town, at_club: Uuid, began: i64, ended: Option<i64>) -> Uuid {
    let id = membership(t, at_club, began).await;
    if let Some(days_ago) = ended {
        let state = if days_ago > 0 { "ended" } else { "active" };
        sqlx::query("UPDATE memberships.membership SET ends_on = $2, state = $3 WHERE id = $1")
            .bind(id)
            .bind(ago(days_ago))
            .bind(state)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    id
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_at_the_end_are_those_before_and_who_came_less_who_left(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    let family = Uuid::now_v7();
    t.sql(&format!("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ('{family}', 'Family', 'monthly')")).await.unwrap();
    // The span is 28 days, up to yesterday.
    let stays = held(&t, t.club, 100, None).await;
    held(&t, t.club, 5, None).await;
    held(&t, t.club, 100, Some(3)).await;
    held(&t, t.club, 4, Some(2)).await;
    let moves = held(&t, t.other, 100, None).await;
    let void = held(&t, t.club, 5, None).await;
    held(&t, t.club, -1, None).await;
    held(&t, t.club, 100, Some(-10)).await;
    let rests = held(&t, t.club, 100, None).await;
    // Of the span before: one that began then, and one that ended then.
    held(&t, t.club, 30, None).await;
    held(&t, t.club, 100, Some(40)).await;
    t.sql(&format!("UPDATE memberships.membership SET void_from = starts_on WHERE id = '{void}'")).await.unwrap();
    t.sql(&format!("INSERT INTO memberships.membership_freeze (id, membership_id, starts_on) VALUES (gen_random_uuid(), '{rests}', '{}')", ago(2)))
        .await
        .unwrap();
    change(&t, moves, 1, "transfer_club", "done", (ago(6), "10:00", "America/New_York"), json!({ "from_club": t.club })).await;
    // It was a family plan until ten days ago. A change that is only planned moves nobody.
    change(&t, stays, 1, "change_plan", "done", (ago(10), "10:00", "America/New_York"), json!({ "from_plan": family })).await;
    change(&t, rests, 1, "change_plan", "scheduled", (ago(-10), "10:00", "America/New_York"), json!({ "from_plan": t.plan })).await;

    let me = with_key(&t.app, ALL).await;
    let all = me.get("/v1/reports/members?by=club").await.body;
    assert_eq!((all["from"].clone(), all["to"].clone(), all["before_to"].clone()), (json!(ago(28)), json!(ago(1)), json!(ago(29))));
    let plain = |s: &Value| ["began", "joined", "left", "moved", "members", "frozen", "leaving"].map(|k| s[k].as_i64().unwrap());
    assert_eq!(plain(&all["total"]), [6, 2, 2, 0, 6, 1, 1]);
    // The other club had no members before, so it stands in no comparison.
    assert_eq!((all["clubs"].as_i64(), all["clubs_compared"].as_i64()), (Some(2), Some(1)));
    let against = |s: &Value| ["members", "joined", "left"].map(|k| (s["against"][k]["now"].as_i64().unwrap(), s["against"][k]["before"].as_i64().unwrap()));
    assert_eq!(against(&all["total"]), [(5, 6), (2, 1), (2, 1)]);
    let row =
        |r: &Value, id: Uuid| r["rows"].as_array().unwrap().iter().find(|r| r["id"] == json!(id)).unwrap_or_else(|| panic!("no {id} in {r}"))["sums"].clone();
    assert_eq!(plain(&row(&all, t.club)), [6, 2, 2, -1, 5, 1, 1]);
    assert_eq!((plain(&row(&all, t.other)), row(&all, t.other)["against"].clone()), ([0, 0, 0, 1, 1, 0, 0], Value::Null));

    let plans = me.get("/v1/reports/members").await.body;
    assert_eq!(plans["total"], all["total"]);
    assert_eq!(plain(&row(&plans, t.plan)), [5, 2, 2, 1, 6, 1, 1]);
    assert_eq!(plain(&row(&plans, family)), [1, 0, 0, -1, 0, 0, 0]);
    assert_eq!(against(&row(&plans, family))[0], (0, 1));

    // Every day follows from the one before, at one club and at both.
    for (scope, moved) in [(String::new(), 0), (format!("&scope=club:{}", t.club), -1), (format!("&scope=club:{}", t.other), 1)] {
        for span in ["", "&days=6", "&days=300", "&against=year"] {
            let one = me.get(&format!("/v1/reports/members?by=club&to={}{scope}{span}", ago(1))).await.body;
            let mut on = one["total"]["began"].as_i64().unwrap();
            for d in one["days"].as_array().unwrap() {
                on += d["joined"].as_i64().unwrap() - d["left"].as_i64().unwrap() + d["moved"].as_i64().unwrap();
                assert_eq!(d["members"].as_i64(), Some(on), "{scope}{span} {d}");
            }
            assert_eq!(one["total"]["members"].as_i64(), Some(on));
            let days_moved: i64 = one["days"].as_array().unwrap().iter().map(|d| d["moved"].as_i64().unwrap()).sum();
            assert_eq!(days_moved, moved, "{scope}{span}");
        }
    }
    // Behind every number of a row are as many people, at the club and on the plan where they were then.
    for (by, report) in [("club", &all), ("plan", &plans)] {
        for r in report["rows"].as_array().unwrap() {
            for number in ["joined", "left"] {
                let rows =
                    me.get(&format!("/v1/reports/rows/page?number={number}&from={}&day={}&by={by}&key={}", ago(28), ago(1), r["id"].as_str().unwrap())).await;
                assert_eq!(rows.body["total"]["value"], r["sums"][number], "{number} {by} {}", rows.body);
                assert_eq!(rows.body["rows"].as_array().unwrap().len() as i64, r["sums"][number].as_i64().unwrap());
            }
        }
    }
    let r = me.get(&format!("/v1/reports/rows/page?number=left&day={}&by=age&key=1", ago(1))).await;
    assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("by")));
    let found = me.get("/v1/reports/members?search=fam&sort=name").await.body;
    assert_eq!((found["rows"].as_array().unwrap().len(), &found["total"]), (1, &all["total"]));

    // Who may see one club gets that one, and no other by its id.
    Browser::staff(&t.app, "grace@example.com", &[]).await;
    t.sql("INSERT INTO platform.role (id, name, permissions) VALUES (gen_random_uuid(), 'Members', '{reports.read,memberships.read}')").await.unwrap();
    let one = Browser::staff(&t.app, "ada@example.com", &[("Members", Some(vec![t.other]))]).await;
    let seen = one.get("/v1/reports/members?by=club").await.body;
    assert_eq!((seen["clubs"].as_i64(), plain(&seen["total"])), (Some(1), [0, 0, 0, 1, 1, 0, 0]));
    for (query, field) in
        [(format!("scope=club:{}", t.club), "scope"), ("by=age".into(), "by"), ("sort=price".into(), "sort"), (format!("to={}", today()), "to")]
    {
        let r = one.get(&format!("/v1/reports/members?{query}")).await;
        assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!(field)), "{query}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_stays_is_counted_from_their_own_first_day(pool: PgPool) {
    let t = Town::new(pool).await;
    // By the database's own calendar: all of them joined on the 10th, thirteen months before this one.
    let joined = async |club: Uuid, how: &str, ends: &str| {
        let id = membership(&t, club, 1).await;
        t.sql(&format!(
            "UPDATE memberships.membership m SET starts_on = d.day, ends_on = {ends}, state = CASE WHEN {ends} IS NULL THEN 'active' ELSE 'ended' END FROM (SELECT (date_trunc('month', now()) - interval '13 months')::date + 9 AS day) d WHERE m.id = '{id}';
             INSERT INTO memberships.membership_start (membership_id, how, life, reason, made_by) VALUES ('{id}', '{how}', '{{}}', 'New', '{{}}')"
        ))
        .await
        .unwrap();
        id
    };
    joined(t.club, "joined", "NULL").await;
    joined(t.club, "joined", "(d.day + interval '3 months')::date").await;
    joined(t.club, "joined", "(d.day + interval '3 months')::date - 1").await;
    joined(t.club, "joined", "d.day + 5").await;
    joined(t.club, "brought_in", "NULL").await;
    let void = joined(t.club, "joined", "NULL").await;
    t.sql(&format!("UPDATE memberships.membership SET void_from = starts_on WHERE id = '{void}'")).await.unwrap();
    // It went to the other club later, and still counts where it joined.
    let moves = joined(t.other, "joined", "NULL").await;
    change(&t, moves, 1, "transfer_club", "done", (ago(20), "10:00", "America/New_York"), json!({ "from_club": t.club })).await;

    let me = with_key(&t.app, ALL).await;
    let all = me.get("/v1/reports/staying").await.body;
    let rows = all["rows"].as_array().unwrap();
    assert_eq!((rows.len(), &all["after"], &all["brought_in"]), (26, &json!([1, 3, 6, 12, 24]), &json!(1)));
    let filled: Vec<_> = rows.iter().filter(|r| r["joined"] != 0).collect();
    assert_eq!(filled.len(), 1, "{all}");
    assert_eq!(filled[0]["joined"], 5);
    assert_eq!(filled[0]["stayed"].as_array().unwrap()[..3], [json!(4), json!(3), json!(2)], "{}", filled[0]);
    // Nobody can have been there for two years, and in the month that goes on not even for one month.
    assert_eq!((&filled[0]["stayed"][4], &rows[0]["stayed"]), (&Value::Null, &json!([null, null, null, null, null])));
    assert!(rows[25]["stayed"].as_array().unwrap().iter().all(|n| n == 0), "{}", rows[25]);

    let of = async |club: Uuid| {
        me.get(&format!("/v1/reports/staying?scope=club:{club}")).await.body["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["joined"].as_i64().unwrap())
            .sum::<i64>()
    };
    assert_eq!((of(t.club).await, of(t.other).await), (5, 0));
    let none = with_key(&t.app, &["reports.read", "schedule.read"]).await;
    assert_eq!(none.get("/v1/reports/staying").await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_report_is_for_whoever_runs_the_club_or_plans_its_classes(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    class(&t, t.club, 1, 10, [3, 0, 0, 0]).await;
    membership(&t, t.club, 1).await;
    Browser::staff(&t.app, "grace@example.com", &[]).await;
    let day = ago(1);
    let rows = |number: &str| format!("/v1/reports/rows/page?number={number}&day={day}");
    let of_members = ["joined", "cancelled", "left"].map(rows).into_iter().chain(["/v1/reports/members".into(), "/v1/reports/staying".into()]);
    let of_members: Vec<String> = of_members.collect();
    let of_classes = ["/v1/reports/attendance".to_string(), rows("attendance")];
    let taught = format!("/v1/reports/rows/page?number=taught&day={day}&by=coach&key={}", t.coaches[0]);
    let both =
        [format!("/v1/reports/overview?day={day}"), format!("/v1/reports/unusual?day={day}"), "/v1/reports".into(), "/v1/reports/coaches".into(), taught];

    let refused = async |who: &Browser, paths: &[String]| {
        let mut answers = Vec::new();
        for path in paths {
            answers.push(who.get(path).await.status == 403);
        }
        answers
    };
    for (role, members, classes, some) in [
        ("Club manager", true, true, true),
        ("Finance", true, false, true),
        ("Schedule manager", false, true, true),
        ("Front desk", false, false, false),
        ("Member services", false, false, false),
        ("Read only", false, false, false),
        ("Coach", false, false, false),
        ("Content editor", false, false, false),
        ("Content approver", false, false, false),
    ] {
        let who = Browser::staff(&t.app, &format!("{}@example.com", role.to_lowercase().replace(' ', ".")), &[(role, None)]).await;
        for (paths, may) in [(&of_members[..], members), (&of_classes[..], classes), (&both[..], some)] {
            assert_eq!(refused(&who, paths).await, vec![!may; paths.len()], "{role}: {paths:?}");
        }
    }

    // Whoever plans the classes gets the one number about them, and nobody's name.
    let plans = Browser::staff(&t.app, "schedule.manager@example.com", &[]).await;
    let report = plans.get(&both[0]).await.body;
    let codes: Vec<&str> = report["numbers"].as_array().unwrap().iter().map(|n| n["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["attendance"]);
    let there = plans.get(&of_classes[1]).await.body;
    assert_eq!((there["rows"].as_array().unwrap().len(), &there["rows"][0]["person_id"], &there["rows"][0]["price_minor"]), (1, &Value::Null, &Value::Null));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_coaches_taught_is_what_payroll_says(pool: PgPool) {
    let t = Town::new(pool).await;
    long_open(&t).await;
    // One hour each. Two in the span at the first club, one at the second, and one in each of two spans before.
    let first = class(&t, t.club, 1, 10, [6, 0, 0, 0]).await;
    let second = class(&t, t.club, 3, 10, [5, 0, 0, 0]).await;
    let there = class(&t, t.other, 2, 10, [3, 0, 0, 0]).await;
    let before = class(&t, t.club, 14, 10, [4, 0, 0, 0]).await;
    let off = class(&t, t.club, 2, 10, [0, 0, 0, 0]).await;
    t.sql(&format!("UPDATE bookings.session SET state = 'cancelled', cancel_reason = 'No coach' WHERE id = '{off}'")).await.unwrap();
    let [one, two] = [&t.coaches[0], &t.coaches[1]];
    // By the hour, by the class, and without a rate. In the second class the other one stood in.
    for (session, coach, role, pay, removed) in [
        (first, one, "lead", "'hour', 4000, 'USD'", "NULL"),
        (first, two, "assistant", "'session', 1500, 'USD'", "NULL"),
        (second, one, "lead", "'hour', 4000, 'USD'", "now()"),
        (second, two, "cover", "'session', 3000, 'USD'", "NULL"),
        (there, one, "lead", "NULL, NULL, NULL", "NULL"),
        (before, one, "lead", "'hour', 4000, 'USD'", "NULL"),
        (off, one, "lead", "'hour', 4000, 'USD'", "NULL"),
    ] {
        t.sql(&format!(
            "INSERT INTO bookings.session_staff (id, session_id, instructor_id, role, pay_basis, pay_minor, pay_currency, removed_at) VALUES (gen_random_uuid(), '{session}', '{coach}', '{role}', {pay}, {removed})"
        ))
        .await
        .unwrap();
    }
    t.sql(&format!(
        "INSERT INTO bookings.cover_request (id, session_id, staff_id, state, taken_by_id, taken_at)
           SELECT gen_random_uuid(), session_id, id, 'taken', '{two}'::uuid, now() FROM bookings.session_staff WHERE session_id = '{second}' AND removed_at IS NOT NULL;
         INSERT INTO bookings.cover_request (id, session_id, staff_id, state) SELECT gen_random_uuid(), session_id, id, x.state FROM bookings.session_staff, (VALUES ('open'), ('withdrawn')) x (state)
           WHERE session_id = '{there}'"
    ))
    .await
    .unwrap();
    let me = with_key(&t.app, &["schedule.read", "schedule.write"]).await;
    let ask = async |more: &str| me.get(&format!("/v1/reports/coaches?from={}&to={}{more}", ago(7), ago(1))).await.body;
    let all = ask("").await;
    assert_eq!((&all["before_from"], &all["clubs"], &all["clubs_compared"], &all["most_days"]), (&json!(ago(14)), &json!(2), &json!(1), &Value::Null));
    let row = |r: &Value, of: &str| r["rows"].as_array().unwrap().iter().find(|r| r["id"] == of).unwrap()["sums"].clone();
    assert_eq!(
        row(&all, one),
        json!({ "led": 2, "assisted": 0, "covered": 0, "minutes": 120, "now": 60, "before": 60, "percent": 0.0, "cover_asked": 2, "cover_found": 1, "no_rate": 1, "pay": [{ "currency": "USD", "amount_minor": 4000 }] })
    );
    assert_eq!(
        row(&all, two),
        json!({ "led": 0, "assisted": 1, "covered": 1, "minutes": 120, "now": 120, "before": 0, "percent": null, "cover_asked": 0, "cover_found": 0, "no_rate": 0, "pay": [{ "currency": "USD", "amount_minor": 4500 }] })
    );
    let clubs = ask("&by=club").await;
    assert_eq!(clubs["total"], all["total"]);
    assert_eq!((&all["total"]["minutes"], &all["total"]["pay"][0]["amount_minor"]), (&json!(240), &json!(8500)));
    // The hours and the money of a club are those of its payroll.
    for club in [t.club, t.other] {
        let paid = me.get(&format!("/v1/payroll?club_id={club}&from={}&to={}", ago(7), ago(1))).await.body;
        let sum = |what: &str| paid.as_array().unwrap().iter().map(|p| p[what].as_i64().unwrap_or(0)).sum::<i64>();
        let its = row(&clubs, &club.to_string());
        assert_eq!((its["minutes"].as_i64(), its["pay"][0]["amount_minor"].as_i64().unwrap_or(0)), (Some(sum("minutes")), sum("amount_minor")));
    }
    // Behind the hours of a coach stand the classes.
    for coach in [one, two] {
        let behind = me.get(&format!("/v1/reports/rows/page?number=taught&from={}&day={}&by=coach&key={coach}", ago(7), ago(1))).await.body;
        assert_eq!((&behind["total"]["value"], behind["rows"].as_array().unwrap().len()), (&json!(120), 2), "{behind}");
        assert!(behind["rows"].as_array().unwrap().iter().all(|r| r["role"].is_string()));
    }
    for asked in ["number=taught&day=2026-03-01", "number=taught&day=2026-03-01&by=club&key=x"] {
        assert_eq!(me.get(&format!("/v1/reports/rows/page?{asked}")).await.status, 422, "{asked}");
    }
    // The reports are enough for them, without a right to change the schedule.
    let looks = with_key(&t.app, &["reports.read"]).await;
    let same = looks.get(&format!("/v1/reports/coaches?from={}&to={}", ago(7), ago(1))).await.body;
    assert_eq!(same["total"], all["total"]);
    // Who may only read the schedule sees neither, and who plans one club sees that one.
    let reads = with_key(&t.app, &["schedule.read"]).await;
    assert_eq!(reads.get("/v1/reports/coaches").await.status, 403);
    assert_eq!(reads.get(&format!("/v1/reports/rows/page?number=taught&day=2026-03-01&by=coach&key={one}")).await.status, 403);
    Browser::staff(&t.app, "grace@example.com", &[]).await;
    t.sql("INSERT INTO platform.role (id, name, permissions) VALUES (gen_random_uuid(), 'Planner', '{schedule.write}')").await.unwrap();
    let plans = Browser::staff(&t.app, "ada@example.com", &[("Planner", Some(vec![t.other]))]).await;
    let seen = plans.get(&format!("/v1/reports/coaches?from={}&to={}", ago(7), ago(1))).await.body;
    assert_eq!((&seen["clubs"], &seen["total"]["minutes"], &seen["total"]["pay"]), (&json!(1), &json!(60), &json!([])));
    assert_eq!(plans.get(&format!("/v1/reports/coaches?scope=club:{}", t.club)).await.status, 422);
}
