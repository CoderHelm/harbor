//! A schedule for Tidewater, the invented clubs. Every person and session in it is made up.

use std::collections::HashMap;

use chrono::{Datelike, Days, Duration, NaiveDate, NaiveTime, Utc};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use super::minutes::Stay;
use super::patterns::{self, NewPattern};
use super::rentals::{self, NewRentalDate};
use super::sessions::{self, Assign, Make};
use super::{By, Site, programs, site, time};
use crate::app::App;
use crate::demo::DESK;
use crate::error::Result;

const GROUPS: &[&str] = &["Rowing", "Cycling", "Strength", "Yoga", "Swimming", "Pilates", "Boxing", "Courts and camps"];

type Ages = (Option<i32>, Option<i32>);
const ADULTS: Ages = (Some(16), None);
/// Name, group, kind, minutes, places, waitlist, turnover, qualification with its level, ages, what must cover it, and a line about it.
type Offered = (&'static str, &'static str, &'static str, i32, i32, i32, i32, Option<(&'static str, i32)>, Ages, Option<&'static str>, &'static str);
const ACTIVITIES: &[Offered] = &[
    (
        "Row 45",
        "Rowing",
        "class",
        45,
        12,
        6,
        10,
        Some(("Group fitness", 1)),
        ADULTS,
        Some("classes"),
        "Intervals on the water rowers. Good for beginners who like a clear beat.",
    ),
    ("Ride 45", "Cycling", "class", 45, 20, 8, 10, Some(("Indoor cycling", 1)), ADULTS, Some("classes"), "Hills and sprints in the dark room."),
    (
        "Strength Hour",
        "Strength",
        "class",
        60,
        16,
        6,
        10,
        Some(("Group fitness", 1)),
        ADULTS,
        Some("classes"),
        "Barbells and kettlebells in small groups, with someone watching your form.",
    ),
    ("Morning Flow", "Yoga", "class", 60, 22, 8, 15, Some(("Yoga teacher", 1)), ADULTS, Some("classes"), "A steady flow to begin the day."),
    ("Slow Yoga", "Yoga", "class", 75, 22, 4, 15, Some(("Yoga teacher", 1)), ADULTS, Some("classes"), "Long holds and quiet. Bring a warm layer."),
    ("Aqua Fit", "Swimming", "class", 45, 24, 4, 0, Some(("Lifeguard", 1)), ADULTS, Some("classes"), "Exercise in warm water, easy on the joints."),
    (
        "Masters Swim",
        "Swimming",
        "class",
        60,
        30,
        6,
        0,
        Some(("Swim teacher", 2)),
        ADULTS,
        Some("classes"),
        "A coached set for people who already swim a mile.",
    ),
    (
        "Family Swim",
        "Swimming",
        "class",
        60,
        30,
        6,
        0,
        Some(("Lifeguard", 1)),
        (None, None),
        Some("classes"),
        "Warm water, floats and games for all ages. Children under eight swim beside an adult.",
    ),
    ("Mat Pilates", "Pilates", "class", 50, 14, 6, 10, Some(("Group fitness", 1)), ADULTS, Some("classes"), "Control, breath and a strong middle."),
    (
        "Boxing Basics",
        "Boxing",
        "class",
        50,
        16,
        6,
        10,
        Some(("Boxing coach", 1)),
        ADULTS,
        Some("classes"),
        "Stance, guard and the first six punches. Gloves are here.",
    ),
    (
        "Learn to Swim",
        "Swimming",
        "course",
        30,
        8,
        6,
        0,
        Some(("Swim teacher", 1)),
        (Some(4), Some(12)),
        None,
        "Small groups by level, with the same teacher all term.",
    ),
    ("Break Camp", "Courts and camps", "camp", 390, 24, 10, 0, None, (Some(5), Some(14)), None, "Pool, courts and a workshop every day of the school break."),
    ("Futsal League", "Courts and camps", "league", 60, 40, 0, 10, None, ADULTS, None, "Five a side, one game a week."),
    ("Personal Training", "Strength", "appointment", 60, 1, 0, 0, Some(("Group fitness", 2)), ADULTS, Some("coaching"), "An hour with a coach, for you alone."),
];

/// Name, a line about them, clubs, qualifications with level and days until they run out, and pay.
type Coach = (&'static str, &'static str, &'static [&'static str], &'static [(&'static str, i32, Option<i64>)], (&'static str, i64));
const COACHES: &[Coach] = &[
    (
        "Maya Lindqvist",
        "Rowed for ten years and now makes other people do it.",
        &["Harbour"],
        &[("Group fitness", 2, Some(400)), ("Indoor cycling", 1, Some(210))],
        ("session", 4_500),
    ),
    ("Omar Dahl", "Night swimmer, early riser.", &["Harbour", "North Shore"], &[("Swim teacher", 3, Some(320)), ("Lifeguard", 1, Some(12))], ("hour", 3_800)),
    ("Ines Calloway", "Teaches the slow class and means it.", &["Harbour", "North Shore"], &[("Yoga teacher", 2, None)], ("session", 5_200)),
    (
        "Theo Marchetti",
        "Former track cyclist. Plays terrible music on purpose.",
        &["Harbour"],
        &[("Indoor cycling", 2, Some(95)), ("Group fitness", 1, Some(260))],
        ("session", 4_800),
    ),
    (
        "Priya Santoro",
        "Amateur champion, patient teacher.",
        &["Harbour", "Foundry"],
        &[("Boxing coach", 2, Some(500)), ("Group fitness", 1, Some(-6))],
        ("session", 5_000),
    ),
    ("Jonas Whitlock", "Strength coach. Will ask how you slept.", &["Harbour"], &[("Group fitness", 3, Some(610))], ("hour", 5_500)),
    ("Keiko Varga", "Twenty years of mats.", &["Harbour", "Lakeside"], &[("Yoga teacher", 1, None), ("Group fitness", 2, Some(180))], ("session", 4_600)),
    (
        "Rafael Moss",
        "Has taught four hundred children to put their face in the water.",
        &["Harbour"],
        &[("Swim teacher", 2, Some(140)), ("Lifeguard", 1, Some(300))],
        ("hour", 3_600),
    ),
    (
        "Linnea Okafor",
        "Runs the camps and most of the clipboards.",
        &["Harbour", "North Shore"],
        &[("Swim teacher", 1, Some(75)), ("Lifeguard", 1, Some(75))],
        ("hour", 3_200),
    ),
    (
        "Silas Quill",
        "Rides, rows, never early.",
        &["North Shore", "Lakeside"],
        &[("Indoor cycling", 1, Some(330)), ("Group fitness", 1, Some(330))],
        ("session", 4_200),
    ),
    (
        "Wilhelmina Castellan Oyelaran",
        "Teaches at three clubs and knows every parking spot.",
        &["Harbour", "Foundry", "Lakeside"],
        &[("Group fitness", 2, Some(450)), ("Yoga teacher", 1, None), ("Boxing coach", 1, Some(200))],
        ("session", 4_900),
    ),
    (
        "Tobias Fennimore",
        "Plays the cello before class. Nobody minds.",
        &["North Shore"],
        &[("Yoga teacher", 2, None), ("Group fitness", 1, Some(290))],
        ("session", 4_700),
    ),
    ("Marisol Quist", "Counts in three languages.", &["North Shore"], &[("Indoor cycling", 2, Some(240)), ("Group fitness", 1, Some(240))], ("session", 4_600)),
    ("Anneke Rusk", "Quiet voice, long holds.", &["Lakeside"], &[("Yoga teacher", 2, None)], ("session", 4_800)),
    (
        "Dario Pell",
        "Started as a member here and never went home.",
        &["Lakeside"],
        &[("Indoor cycling", 1, Some(150)), ("Group fitness", 2, Some(380))],
        ("session", 4_500),
    ),
    ("Bea Thornquist", "Lifts early, boxes late.", &["Foundry"], &[("Boxing coach", 2, Some(420)), ("Group fitness", 2, Some(420))], ("session", 5_100)),
    (
        "Idris Calder",
        "Climbs at the weekend and stretches for a living.",
        &["Foundry"],
        &[("Group fitness", 2, Some(170)), ("Yoga teacher", 1, None)],
        ("session", 4_600),
    ),
];

const SPACES: &[(&str, &str, &str, i32)] = &[
    ("Harbour", "studio", "Studio 1", 30),
    ("Harbour", "studio", "Studio 2", 20),
    ("Harbour", "studio", "Ride Room", 20),
    ("Harbour", "studio", "Rowing Loft", 14),
    ("Harbour", "pool", "Main Pool", 60),
    ("Harbour", "pool", "Small Pool", 20),
    ("Harbour", "court", "Sports Hall", 80),
    ("Harbour", "court", "Sports Hall North", 40),
    ("Harbour", "court", "Sports Hall South", 40),
    ("Harbour", "room", "Boxing Room", 18),
    ("North Shore", "studio", "Studio", 26),
    ("North Shore", "studio", "Ride Room", 20),
    ("North Shore", "pool", "Pool", 40),
    ("Lakeside", "studio", "Lake Studio", 28),
    ("Lakeside", "studio", "Ride Room", 20),
    ("Foundry", "studio", "Forge", 24),
    ("Foundry", "room", "Ring", 16),
];

/// Club, weekdays, time, activity, space, coach, and how full it gets in a hundred.
type Weekly = (&'static str, &'static [i32], &'static str, &'static str, &'static str, &'static str, i32);
const WEEK: &[Weekly] = &[
    ("Harbour", &[1, 3, 5], "06:00", "Ride 45", "Ride Room", "Theo Marchetti", 90),
    ("Harbour", &[2, 4], "06:15", "Row 45", "Rowing Loft", "Maya Lindqvist", 85),
    ("Harbour", &[1, 3, 5], "06:30", "Masters Swim", "Main Pool", "Omar Dahl", 60),
    ("Harbour", &[1, 2, 3, 4, 5], "07:00", "Morning Flow", "Studio 1", "Ines Calloway", 70),
    ("Harbour", &[1, 3, 5], "07:15", "Strength Hour", "Studio 2", "Jonas Whitlock", 95),
    ("Harbour", &[2, 4], "07:30", "Ride 45", "Ride Room", "Theo Marchetti", 65),
    ("Harbour", &[2, 4], "09:30", "Aqua Fit", "Small Pool", "Rafael Moss", 55),
    ("Harbour", &[1, 3], "10:00", "Mat Pilates", "Studio 2", "Keiko Varga", 75),
    ("Harbour", &[2, 4, 5], "10:15", "Slow Yoga", "Studio 1", "Ines Calloway", 45),
    ("Harbour", &[1, 2, 3, 4, 5], "12:10", "Row 45", "Rowing Loft", "Maya Lindqvist", 50),
    ("Harbour", &[1, 3, 5], "12:15", "Strength Hour", "Studio 2", "Jonas Whitlock", 80),
    ("Harbour", &[2, 4], "12:15", "Mat Pilates", "Studio 2", "Keiko Varga", 60),
    ("Harbour", &[1, 2, 3, 4], "17:30", "Ride 45", "Ride Room", "Theo Marchetti", 100),
    ("Harbour", &[1, 3], "17:30", "Boxing Basics", "Boxing Room", "Priya Santoro", 100),
    ("Harbour", &[2, 4], "17:45", "Strength Hour", "Studio 2", "Jonas Whitlock", 100),
    ("Harbour", &[1, 2, 3, 4], "18:00", "Slow Yoga", "Studio 1", "Keiko Varga", 85),
    ("Harbour", &[1, 2, 3, 4], "18:15", "Row 45", "Rowing Loft", "Maya Lindqvist", 100),
    ("Harbour", &[2, 4], "18:30", "Boxing Basics", "Boxing Room", "Priya Santoro", 80),
    ("Harbour", &[1, 3], "18:30", "Mat Pilates", "Studio 2", "Wilhelmina Castellan Oyelaran", 90),
    ("Harbour", &[1, 3, 4], "19:00", "Ride 45", "Ride Room", "Theo Marchetti", 70),
    ("Harbour", &[2, 4], "19:00", "Masters Swim", "Main Pool", "Omar Dahl", 50),
    ("Harbour", &[5], "17:30", "Slow Yoga", "Studio 1", "Wilhelmina Castellan Oyelaran", 55),
    ("Harbour", &[6, 7], "08:30", "Ride 45", "Ride Room", "Theo Marchetti", 100),
    ("Harbour", &[6, 7], "09:00", "Morning Flow", "Studio 1", "Ines Calloway", 90),
    ("Harbour", &[6], "09:00", "Row 45", "Rowing Loft", "Maya Lindqvist", 100),
    ("Harbour", &[6], "10:30", "Boxing Basics", "Boxing Room", "Priya Santoro", 95),
    // The coach who can sign in teaches twice on every day, so that one class without a coach never leaves a day empty.
    ("Harbour", &[1, 2, 3, 4, 5, 6, 7], "12:30", "Boxing Basics", "Boxing Room", "Priya Santoro", 75),
    ("Harbour", &[5, 7], "17:30", "Boxing Basics", "Boxing Room", "Priya Santoro", 60),
    ("Harbour", &[6, 7], "10:30", "Strength Hour", "Studio 2", "Jonas Whitlock", 75),
    ("Harbour", &[7], "17:00", "Slow Yoga", "Studio 1", "Keiko Varga", 60),
    // Three days a week, so that a family finds one in any seven days.
    ("Harbour", &[3], "17:30", "Family Swim", "Main Pool", "Rafael Moss", 45),
    ("Harbour", &[6, 7], "12:00", "Family Swim", "Main Pool", "Rafael Moss", 55),
    ("North Shore", &[1, 3, 5], "06:30", "Ride 45", "Ride Room", "Silas Quill", 80),
    ("North Shore", &[2, 4], "06:30", "Strength Hour", "Studio", "Silas Quill", 75),
    ("North Shore", &[1, 2, 3, 4, 5], "09:00", "Morning Flow", "Studio", "Tobias Fennimore", 75),
    ("North Shore", &[1, 3, 5], "10:30", "Mat Pilates", "Studio", "Tobias Fennimore", 65),
    ("North Shore", &[2, 4], "11:00", "Aqua Fit", "Pool", "Linnea Okafor", 50),
    ("North Shore", &[1, 3, 5], "12:15", "Ride 45", "Ride Room", "Marisol Quist", 70),
    ("North Shore", &[2, 4], "14:00", "Slow Yoga", "Studio", "Ines Calloway", 60),
    ("North Shore", &[1, 2, 3, 4, 5], "17:30", "Ride 45", "Ride Room", "Marisol Quist", 100),
    ("North Shore", &[1, 2, 3, 4], "18:00", "Strength Hour", "Studio", "Silas Quill", 85),
    ("North Shore", &[2, 4], "19:30", "Slow Yoga", "Studio", "Tobias Fennimore", 60),
    ("North Shore", &[6], "08:00", "Masters Swim", "Pool", "Omar Dahl", 55),
    ("North Shore", &[6, 7], "09:00", "Ride 45", "Ride Room", "Marisol Quist", 95),
    ("North Shore", &[6, 7], "09:30", "Morning Flow", "Studio", "Tobias Fennimore", 85),
    ("North Shore", &[6, 7], "11:00", "Strength Hour", "Studio", "Marisol Quist", 70),
    ("North Shore", &[7], "16:30", "Slow Yoga", "Studio", "Tobias Fennimore", 60),
    ("Lakeside", &[1, 3, 5], "06:15", "Ride 45", "Ride Room", "Dario Pell", 85),
    ("Lakeside", &[2, 4], "06:30", "Morning Flow", "Lake Studio", "Anneke Rusk", 70),
    ("Lakeside", &[2, 4, 6], "08:00", "Mat Pilates", "Lake Studio", "Wilhelmina Castellan Oyelaran", 70),
    ("Lakeside", &[1, 3, 5], "08:30", "Morning Flow", "Lake Studio", "Anneke Rusk", 75),
    ("Lakeside", &[1, 2, 3, 4, 5], "12:00", "Strength Hour", "Lake Studio", "Dario Pell", 80),
    ("Lakeside", &[1, 3], "17:30", "Ride 45", "Ride Room", "Dario Pell", 100),
    ("Lakeside", &[2, 4], "17:30", "Strength Hour", "Lake Studio", "Dario Pell", 95),
    ("Lakeside", &[5, 7], "17:30", "Ride 45", "Ride Room", "Silas Quill", 75),
    ("Lakeside", &[1, 2, 3, 4], "18:45", "Slow Yoga", "Lake Studio", "Anneke Rusk", 100),
    ("Lakeside", &[6, 7], "09:30", "Ride 45", "Ride Room", "Dario Pell", 90),
    ("Lakeside", &[6, 7], "10:00", "Morning Flow", "Lake Studio", "Anneke Rusk", 80),
    ("Lakeside", &[6], "11:30", "Mat Pilates", "Lake Studio", "Keiko Varga", 60),
    ("Lakeside", &[7], "11:30", "Strength Hour", "Lake Studio", "Dario Pell", 65),
    ("Foundry", &[1, 3, 5], "06:00", "Strength Hour", "Forge", "Bea Thornquist", 90),
    ("Foundry", &[2, 4], "06:00", "Boxing Basics", "Ring", "Bea Thornquist", 80),
    ("Foundry", &[1, 3, 5], "09:00", "Boxing Basics", "Ring", "Wilhelmina Castellan Oyelaran", 80),
    ("Foundry", &[2, 4], "09:00", "Mat Pilates", "Forge", "Idris Calder", 65),
    ("Foundry", &[1, 2, 3, 4, 5], "12:00", "Strength Hour", "Forge", "Idris Calder", 85),
    ("Foundry", &[1, 2, 3, 4, 5], "17:30", "Strength Hour", "Forge", "Bea Thornquist", 100),
    ("Foundry", &[1, 2, 3, 4], "18:45", "Slow Yoga", "Forge", "Idris Calder", 75),
    ("Foundry", &[1, 3], "19:00", "Boxing Basics", "Ring", "Bea Thornquist", 100),
    ("Foundry", &[6, 7], "09:00", "Strength Hour", "Forge", "Bea Thornquist", 95),
    ("Foundry", &[6, 7], "10:30", "Mat Pilates", "Forge", "Idris Calder", 75),
    ("Foundry", &[6], "10:30", "Boxing Basics", "Ring", "Bea Thornquist", 90),
    ("Foundry", &[6, 7], "12:00", "Strength Hour", "Forge", "Bea Thornquist", 70),
    ("Foundry", &[7], "17:00", "Slow Yoga", "Forge", "Idris Calder", 60),
];

const TERM: u64 = 7 * 10 - 1;

struct Town {
    sites: HashMap<&'static str, Site>,
    activity: HashMap<&'static str, Uuid>,
    space: HashMap<(&'static str, &'static str), Uuid>,
    coach: HashMap<&'static str, Uuid>,
    level: Vec<Uuid>,
}

/// Fills an empty schedule. Does nothing when there is one already, so running the demo twice changes nothing.
pub async fn seed(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let (there,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM bookings.activity)").fetch_one(&mut *tx).await?;
    if there {
        return Ok(());
    }
    let actor = By::from(json!({ "kind": "command", "name": "Command line" }));
    let Some(town) = lay_out(&mut tx).await? else { return Ok(()) };
    // Programs first, so that their rooms and teachers are theirs.
    terms(&mut tx, &actor, &town).await?;
    camp(&mut tx, &actor, &town).await?;
    league(&mut tx, &actor, &town).await?;
    let mut share: HashMap<Uuid, i32> = HashMap::new();
    for w in WEEK {
        share.insert(weekly(&mut tx, &actor, &town, w).await?, w.6);
    }
    everyday(&mut tx, &actor, &town).await?;
    fill(&mut tx, &share).await?;
    around(&mut tx, &town).await?;
    tx.commit().await?;
    app.publish().await;
    Ok(())
}

async fn lay_out(tx: &mut PgConnection) -> Result<Option<Town>> {
    let mut sites = HashMap::new();
    for name in ["Harbour", "North Shore", "Lakeside", "Foundry"] {
        let row: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM platform.club WHERE name = $1").bind(format!("Tidewater {name}")).fetch_optional(&mut *tx).await?;
        let Some((id,)) = row else { return Ok(None) };
        sites.insert(name, site(tx, id).await?);
    }
    sqlx::query("UPDATE catalog.plan SET coaching = true WHERE name = 'All Clubs'").execute(&mut *tx).await?;
    let popular = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bookings.booking_rule (id, name, who, opens_days, cancel_minutes, waitlist_cutoff_minutes, late_cancel, no_show, fee_minor)
         VALUES ($1, 'Popular classes', 'members', 7, 720, 120, 'fee', 'fee', 1000), ($2, 'Programs and courts', 'everyone', 90, 1440, 720, 'none', 'none', NULL)",
    )
    .bind(popular)
    .bind(Uuid::now_v7())
    .execute(&mut *tx)
    .await?;
    let mut group = HashMap::new();
    for name in GROUPS {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO bookings.activity_group (id, name) VALUES ($1, $2)").bind(id).bind(name).execute(&mut *tx).await?;
        group.insert(*name, id);
    }
    let mut kinds = HashMap::new();
    for name in ["Group fitness", "Indoor cycling", "Yoga teacher", "Swim teacher", "Lifeguard", "Boxing coach"] {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO bookings.qualification_kind (id, name) VALUES ($1, $2)").bind(id).bind(name).execute(&mut *tx).await?;
        kinds.insert(name, id);
    }
    let mut activity = HashMap::new();
    for (name, in_group, kind, minutes, capacity, waitlist, turnover, needs, ages, covered, about) in ACTIVITIES {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO bookings.activity (id, group_id, kind, name, description, min_age, max_age, minutes, capacity, waitlist_size, turnover_minutes, rule_id, qualification_id, qualification_level, entitlement, picks_spot)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, coalesce($12, (SELECT id FROM bookings.booking_rule WHERE is_default)), $13, $14, $15, $16)",
        )
        .bind(id)
        .bind(group[in_group])
        .bind(kind)
        .bind(name)
        .bind(about)
        .bind(ages.0)
        .bind(ages.1)
        .bind(minutes)
        .bind(capacity)
        .bind(waitlist)
        .bind(turnover)
        .bind((*name == "Ride 45").then_some(popular))
        .bind(needs.map(|n| kinds[n.0]))
        .bind(needs.map_or(1, |n| n.1))
        .bind(covered)
        .bind(*name == "Ride 45")
        .execute(&mut *tx)
        .await?;
        activity.insert(*name, id);
    }
    // What one club does differently: a smaller room, and no rowing outside Harbour.
    sqlx::query("INSERT INTO bookings.activity_club (activity_id, club_id, capacity) VALUES ($1, $2, 14)")
        .bind(activity["Strength Hour"])
        .bind(sites["North Shore"].id)
        .execute(&mut *tx)
        .await?;
    for club in ["North Shore", "Lakeside", "Foundry"] {
        sqlx::query("INSERT INTO bookings.activity_club (activity_id, club_id, offered) VALUES ($1, $2, false)")
            .bind(activity["Row 45"])
            .bind(sites[club].id)
            .execute(&mut *tx)
            .await?;
    }
    let mut space = HashMap::new();
    for (club, kind, name, holds) in SPACES {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO bookings.space (id, club_id, kind, name, holds) VALUES ($1, $2, $3, $4, $5)")
            .bind(id)
            .bind(sites[club].id)
            .bind(kind)
            .bind(name)
            .bind(holds)
            .execute(&mut *tx)
            .await?;
        if *name == "Ride Room" {
            sqlx::query("INSERT INTO bookings.spot (id, space_id, label, row_no, col_no) SELECT gen_random_uuid(), $1, n::text, (n - 1) / 5 + 1, (n - 1) % 5 + 1 FROM generate_series(1, 20) n")
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        space.insert((*club, *name), id);
    }
    let halves =
        json!([{ "space_id": space[&("Harbour", "Sports Hall North")], "cells": [1] }, { "space_id": space[&("Harbour", "Sports Hall South")], "cells": [2] }]);
    sqlx::query("SELECT spaces.divide($1, 1, 2, $2)").bind(space[&("Harbour", "Sports Hall")]).bind(halves).execute(&mut *tx).await?;
    let today = time::today(sites["Harbour"].zone);
    let mut coach = HashMap::new();
    for (name, bio, clubs, holds, pay) in COACHES {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO bookings.instructor (id, name, bio) VALUES ($1, $2, $3)").bind(id).bind(name).bind(bio).execute(&mut *tx).await?;
        for club in *clubs {
            sqlx::query("INSERT INTO bookings.instructor_club (instructor_id, club_id) VALUES ($1, $2)")
                .bind(id)
                .bind(sites[club].id)
                .execute(&mut *tx)
                .await?;
        }
        for (kind, level, left) in *holds {
            sqlx::query("INSERT INTO bookings.instructor_qualification (id, instructor_id, qualification_id, level, issued_on, expires_on) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(Uuid::now_v7())
                .bind(id)
                .bind(kinds[kind])
                .bind(level)
                .bind(today - Days::new(700))
                .bind(left.map(|d| today + Duration::days(d)))
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("INSERT INTO bookings.pay_rate (id, instructor_id, basis, amount_minor, currency, starts_on) VALUES ($1, $2, $3, $4, 'USD', $5)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(pay.0)
            .bind(pay.1)
            .bind(today - Days::new(365))
            .execute(&mut *tx)
            .await?;
        coach.insert(*name, id);
    }
    for (who, days, from, to) in [("Jonas Whitlock", [1, 3, 5], (13, 30), (17, 0)), ("Maya Lindqvist", [2, 4, 5], (14, 0), (17, 30))] {
        sqlx::query("INSERT INTO bookings.instructor_hours (id, instructor_id, club_id, weekday, from_time, to_time) SELECT gen_random_uuid(), $1, $2, d, $4, $5 FROM unnest($3::int[]) d")
            .bind(coach[who])
            .bind(sites["Harbour"].id)
            .bind(days.to_vec())
            .bind(clock(from.0, from.1))
            .bind(clock(to.0, to.1))
            .execute(&mut *tx)
            .await?;
    }
    let mut level = Vec::new();
    for (name, rank) in [("Splash", 1), ("Floaters", 2), ("Swimmers", 3), ("Squad", 4)] {
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO bookings.level (id, group_id, name, rank) VALUES ($1, $2, $3, $4)")
            .bind(id)
            .bind(group["Swimming"])
            .bind(name)
            .bind(rank)
            .execute(&mut *tx)
            .await?;
        level.push(id);
    }
    Ok(Some(Town { sites, activity, space, coach, level }))
}

fn clock(hour: u32, minute: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(hour, minute, 0).unwrap_or_default()
}

/// One line of the week: three weeks behind us, and the pattern's own weeks ahead, the last of them still planned.
async fn weekly(tx: &mut PgConnection, actor: &By, town: &Town, w: &Weekly) -> Result<Uuid> {
    let (club, days, at, activity, room, coach, _) = w;
    let site = &town.sites[club];
    let today = time::today(site.zone);
    let start = programs::monday(today) - Days::new(21);
    let staff = vec![Assign { instructor_id: town.coach[coach], role: Some("lead".into()), reason: None }];
    let id = repeat(tx, actor, town, w, start, None, None).await?;
    let clock = time::read_clock("at", at)?;
    for date in start.iter_days().take_while(|d| *d <= today) {
        let starts = time::moment(site.zone, date.and_time(clock));
        if days.contains(&time::weekday(date)) && starts <= Utc::now() {
            let make = Make {
                space_id: Some(town.space[&(*club, *room)]),
                staff: staff.clone(),
                pattern: Some((id, date)),
                publish: true,
                ..Make::new(town.activity[activity], starts)
            };
            made(sessions::make(tx, actor, site, &make).await)?;
        }
    }
    // Twelve days are public. What comes after waits for a review.
    sqlx::query("UPDATE bookings.session SET state = 'published', published_at = now() WHERE pattern_id = $1 AND state = 'planned' AND starts_at < now() + interval '12 days'")
        .bind(id)
        .execute(tx)
        .await?;
    Ok(id)
}

async fn repeat(
    tx: &mut PgConnection,
    actor: &By,
    town: &Town,
    w: &Weekly,
    starts_on: NaiveDate,
    ends_on: Option<NaiveDate>,
    program: Option<Uuid>,
) -> Result<Uuid> {
    let (club, days, at, activity, room, coach, _) = w;
    let site = &town.sites[club];
    let n = NewPattern {
        activity_id: town.activity[activity],
        club_id: site.id,
        space_id: Some(town.space[&(*club, *room)]),
        offering_id: program,
        part_id: None,
        weekdays: days.to_vec(),
        at_time: (*at).into(),
        minutes: None,
        capacity: None,
        starts_on,
        ends_on,
        weeks_ahead: Some(4),
        publishes: program.is_some(),
        setup_minutes: None,
        turnover_minutes: None,
        staff: vec![Assign { instructor_id: town.coach[coach], role: Some("lead".into()), reason: None }],
        dry_run: false,
    };
    Ok(patterns::add(tx, actor, site, &n, false).await?.0)
}

/// In invented data two things may want the same room. The second one is simply not there.
fn made(result: Result<Uuid>) -> Result<Option<Uuid>> {
    match result {
        Ok(id) => Ok(Some(id)),
        Err(crate::error::Error::Told(p)) if p.status == 409 || p.status == 422 => Ok(None),
        Err(e) => Err(e),
    }
}

fn term_name(date: NaiveDate) -> String {
    let name = match date.month() {
        12 | 1 | 2 => "Winter",
        3..=5 => "Spring",
        6..=8 => "Summer",
        _ => "Autumn",
    };
    // A term that starts in December belongs to the year after.
    format!("{name} term {}", date.year() + i32::from(date.month() == 12))
}

/// With a season before it, sign up opened for those people three days ago, opens for members in six and for everyone in thirteen.
async fn season(tx: &mut PgConnection, club: Uuid, kind: &str, name: &str, days: (NaiveDate, NaiveDate), after: Option<Uuid>) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bookings.season (id, club_id, kind, name, starts_on, ends_on, follows_id, state, returning_opens_at, members_open_at, everyone_opens_at)
         SELECT $1, $2, $3, $4, $5, $6, $7, 'published', CASE WHEN $7::uuid IS NOT NULL THEN hour - interval '3 days' END, CASE WHEN $7::uuid IS NOT NULL THEN hour + interval '6 days' END,
           CASE WHEN $7::uuid IS NOT NULL THEN hour + interval '13 days' END FROM (SELECT date_trunc('hour', now()) AS hour) h",
    )
    .bind(id)
    .bind(club)
    .bind(kind)
    .bind(name)
    .bind(days.0)
    .bind(days.1)
    .bind(after)
    .execute(tx)
    .await?;
    Ok(id)
}

#[derive(Default)]
struct Program<'a> {
    season: Uuid,
    activity: &'a str,
    name: &'a str,
    about: &'a str,
    teaches: Option<Uuid>,
    needs: Option<Uuid>,
    ages: (i32, Option<i32>),
    capacity: i32,
    waitlist: i32,
    team_size: Option<i32>,
}

async fn program(tx: &mut PgConnection, town: &Town, p: Program<'_>) -> Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO bookings.offering (id, season_id, activity_id, name, description, level_taught_id, level_needed_id, min_age, max_age, capacity, waitlist_size, team_size, state)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, 'published')",
    )
    .bind(id)
    .bind(p.season)
    .bind(town.activity[p.activity])
    .bind(p.name)
    .bind(p.about)
    .bind(p.teaches)
    .bind(p.needs)
    .bind(p.ages.0)
    .bind(p.ages.1)
    .bind(p.capacity)
    .bind(p.waitlist)
    .bind(p.team_size)
    .execute(tx)
    .await?;
    Ok(id)
}

/// People of these ages who are in no other program of the season, in an order that is always the same.
async fn some_people(tx: &mut PgConnection, offering: Uuid, ages: (i32, i32), many: i64) -> Result<Vec<Uuid>> {
    let rows: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT p.id FROM people.person p JOIN bookings.offering mine ON mine.id = $1 JOIN bookings.season n ON n.id = mine.season_id
         WHERE date_part('year', age(p.birth_date)) BETWEEN $2 AND $3
           AND NOT EXISTS (SELECT 1 FROM bookings.enrolment e JOIN bookings.offering o ON o.id = e.offering_id WHERE e.person_id = p.id AND o.season_id = n.id)
         ORDER BY p.home_club_id IS DISTINCT FROM n.club_id, md5(p.first_name || p.last_name || p.birth_date) LIMIT $4",
    )
    .bind(offering)
    .bind(ages.0)
    .bind(ages.1)
    .bind(many)
    .fetch_all(tx)
    .await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

async fn put_in(tx: &mut PgConnection, offering: Uuid, person: Uuid, waiting: bool, parts: &[Uuid], from: NaiveDate) -> Result<()> {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO bookings.enrolment (id, offering_id, person_id, state, starts_on, waiting_since) VALUES ($1, $2, $3, $4, $5, clock_timestamp())")
        .bind(id)
        .bind(offering)
        .bind(person)
        .bind(if waiting { "waiting" } else { "enrolled" })
        .bind(from)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO bookings.enrolment_part (enrolment_id, offering_id, part_id, counts) SELECT $1, $2, part, $4 FROM unnest($3::uuid[]) part")
        .bind(id)
        .bind(offering)
        .bind(parts)
        .bind(!waiting)
        .execute(&mut *tx)
        .await?;
    if !waiting {
        programs::seat_person(tx, id).await?;
    }
    Ok(())
}

/// Swimming lessons: a term that is under way, and the next one just opened for sign up.
async fn terms(tx: &mut PgConnection, actor: &By, town: &Town) -> Result<()> {
    let site = &town.sites["Harbour"];
    let start = programs::monday(time::today(site.zone)) - Days::new(28);
    let end = start + Days::new(TERM);
    let now = season(tx, site.id, "term", &term_name(start), (start, end), None).await?;
    let next_start = end + Days::new(8);
    let next_end = next_start + Days::new(TERM);
    let next = season(tx, site.id, "term", &term_name(next_start), (next_start, next_end), Some(now)).await?;
    // Name, day, time, teacher, level taught, level needed, ages, enrolled and waiting
    type Group = (&'static str, &'static [i32], &'static str, &'static str, usize, Option<usize>, (i32, i32), usize, usize);
    let groups: [Group; 5] = [
        ("Splash, Monday", &[1], "16:00", "Rafael Moss", 0, None, (4, 6), 8, 3),
        ("Floaters, Monday", &[1], "16:40", "Rafael Moss", 1, Some(0), (5, 9), 7, 0),
        ("Splash, Wednesday", &[3], "16:00", "Linnea Okafor", 0, None, (4, 6), 6, 0),
        ("Swimmers, Wednesday", &[3], "16:40", "Rafael Moss", 2, Some(1), (7, 12), 8, 2),
        ("Splash, Saturday", &[6], "11:00", "Linnea Okafor", 0, None, (4, 7), 5, 0),
    ];
    for (name, days, at, coach, teaches, needs, ages, many, waiting) in groups {
        for (season, from, to) in [(now, start, end), (next, next_start, next_end)] {
            let about = "Half an hour a week with the same teacher and no more than eight children.";
            let id = program(
                tx,
                town,
                Program {
                    season,
                    activity: "Learn to Swim",
                    name,
                    about,
                    teaches: Some(town.level[teaches]),
                    needs: needs.map(|n| town.level[n]),
                    ages: (ages.0, Some(ages.1)),
                    capacity: 8,
                    waitlist: 6,
                    team_size: None,
                },
            )
            .await?;
            let line: Weekly = ("Harbour", days, at, "Learn to Swim", "Small Pool", coach, 0);
            repeat(tx, actor, town, &line, from, Some(to), Some(id)).await?;
            let current = season == now;
            let take = if current { many + waiting } else { 2 };
            for (n, person) in some_people(tx, id, ages, take as i64).await?.into_iter().enumerate() {
                let wait = current && n >= many;
                if let Some(level) = needs {
                    level_passed(tx, person, town.level[level], id, start - Days::new(9)).await?;
                }
                put_in(tx, id, person, wait, &[], from).await?;
                if current && n == 0 {
                    level_passed(tx, person, town.level[teaches], id, time::today(site.zone) - Days::new(2)).await?;
                }
            }
            for date in from.iter_days().take_while(|d| current && *d <= time::today(site.zone)) {
                let starts = time::moment(site.zone, date.and_time(time::read_clock("at", at)?));
                if !days.contains(&time::weekday(date)) || starts >= Utc::now() {
                    continue;
                }
                let staff = vec![Assign { instructor_id: town.coach[coach], role: None, reason: None }];
                let make = Make {
                    space_id: Some(town.space[&("Harbour", "Small Pool")]),
                    staff,
                    offering_id: Some(id),
                    publish: true,
                    ..Make::new(town.activity["Learn to Swim"], starts)
                };
                if let Some(session) = made(sessions::make(tx, actor, site, &make).await)? {
                    came(tx, session, id).await?;
                }
            }
        }
    }
    Ok(())
}

async fn level_passed(tx: &mut PgConnection, person: Uuid, level: Uuid, offering: Uuid, on: NaiveDate) -> Result<()> {
    sqlx::query(
        "INSERT INTO bookings.person_level (id, person_id, level_id, offering_id, passed_on, recorded_by) VALUES ($1, $2, $3, $4, $5, 'Rafael Moss') ON CONFLICT DO NOTHING",
    )
    .bind(Uuid::now_v7())
    .bind(person)
    .bind(level)
    .bind(offering)
    .bind(on)
    .execute(tx)
    .await?;
    Ok(())
}

/// Everyone enrolled was at a past session, but for one in nine.
async fn came(tx: &mut PgConnection, session: Uuid, offering: Uuid) -> Result<()> {
    sqlx::query(
        "INSERT INTO bookings.booking (id, session_id, person_id, enrolment_id, state, covered_by)
         SELECT gen_random_uuid(), s.id, e.person_id, e.id, CASE WHEN abs(hashtext(e.person_id::text || s.id::text)) % 9 = 0 THEN 'no_show' ELSE 'attended' END, 'enrolment'
         FROM bookings.enrolment e JOIN bookings.session s ON s.id = $1 WHERE e.offering_id = $2 AND e.state = 'enrolled'
           AND (s.home_team_id IS NULL OR EXISTS (SELECT 1 FROM bookings.team_member m WHERE m.person_id = e.person_id AND m.state = 'playing' AND m.team_id IN (s.home_team_id, s.away_team_id)))
           AND NOT EXISTS (SELECT 1 FROM bookings.booking WHERE session_id = s.id AND person_id = e.person_id AND state <> 'cancelled')",
    )
    .bind(session)
    .bind(offering)
    .execute(tx)
    .await?;
    Ok(())
}

/// A camp of two weeks. Families choose the weeks, and what the child does in the afternoon.
async fn camp(tx: &mut PgConnection, actor: &By, town: &Town) -> Result<()> {
    let site = &town.sites["Harbour"];
    let start = programs::monday(time::today(site.zone)) + Days::new(21);
    let season = season(tx, site.id, "camp", "Break camp", (start, start + Days::new(11)), None).await?;
    let about = "Drop off from half past eight. Lunch is included.";
    let id = program(
        tx,
        town,
        Program { season, activity: "Break Camp", name: "Harbour Break Camp", about, ages: (5, Some(14)), capacity: 40, waitlist: 10, ..Default::default() },
    )
    .await?;
    let mut parts = Vec::new();
    for (name, choice, from, places) in [
        ("Week one", None, Some(0), 24),
        ("Week two", None, Some(7), 24),
        ("Climb and build", Some("Afternoon"), None, 12),
        ("Swim and dive", Some("Afternoon"), None, 14),
        ("Paint and print", Some("Afternoon"), None, 14),
    ] {
        let part = Uuid::now_v7();
        sqlx::query("INSERT INTO bookings.offering_part (id, offering_id, name, choice, starts_on, ends_on, capacity) VALUES ($1, $2, $3, $4, $5, $6, $7)")
            .bind(part)
            .bind(id)
            .bind(name)
            .bind(choice)
            .bind(from.map(|d| start + Days::new(d)))
            .bind(from.map(|d| start + Days::new(d + 4)))
            .bind(places)
            .execute(&mut *tx)
            .await?;
        parts.push(part);
    }
    for day in [0, 1, 2, 3, 4, 7, 8, 9, 10, 11] {
        let starts = time::moment(site.zone, (start + Days::new(day)).and_time(clock(9, 0)));
        let make = Make {
            space_id: Some(town.space[&("Harbour", "Sports Hall")]),
            offering_id: Some(id),
            part_id: Some(parts[usize::from(day > 6)]),
            staff: vec![Assign { instructor_id: town.coach["Linnea Okafor"], role: None, reason: None }],
            publish: true,
            ..Make::new(town.activity["Break Camp"], starts)
        };
        made(sessions::make(tx, actor, site, &make).await)?;
    }
    for (n, person) in some_people(tx, id, (5, 14), 33).await?.into_iter().enumerate() {
        let mut picks = match n % 11 {
            0 => vec![parts[0], parts[1]],
            1..=6 => vec![parts[0]],
            _ => vec![parts[1]],
        };
        picks.push(parts[2 + n % 3]);
        put_in(tx, id, person, false, &picks, start).await?;
    }
    Ok(())
}

/// Four teams, some games played and some to come.
async fn league(tx: &mut PgConnection, actor: &By, town: &Town) -> Result<()> {
    let site = &town.sites["Harbour"];
    let start = programs::monday(time::today(site.zone)) - Days::new(21);
    let season = season(tx, site.id, "league", "Futsal nights", (start, start + Days::new(48)), None).await?;
    let about = "Friday nights in the sports hall. Seven players a team, five on the floor.";
    let id = program(
        tx,
        town,
        Program { season, activity: "Futsal League", name: "Friday futsal", about, ages: (16, None), capacity: 40, team_size: Some(7), ..Default::default() },
    )
    .await?;
    let people = some_people(tx, id, (18, 45), 25).await?;
    let mut teams = Vec::new();
    for (n, name) in ["Quay Rovers", "Low Tide", "Lantern Street", "The Windlass"].into_iter().enumerate() {
        let players: Vec<Uuid> = people.iter().skip(n * 6).take(6).copied().collect();
        let team = Uuid::now_v7();
        sqlx::query("INSERT INTO bookings.team (id, offering_id, name, captain_id) VALUES ($1, $2, $3, $4)")
            .bind(team)
            .bind(id)
            .bind(name)
            .bind(players.first())
            .execute(&mut *tx)
            .await?;
        for p in &players {
            join(tx, id, team, *p, "playing").await?;
            put_in(tx, id, *p, false, &[], start).await?;
        }
        teams.push((team, name));
    }
    if let Some(asked) = people.get(24) {
        join(tx, id, teams[1].0, *asked, "invited").await?;
    }
    // Home, away and the score, two games a week
    let games = [(0, 1, 4, 2), (2, 3, 3, 3), (0, 2, 1, 5), (1, 3, 2, 0), (0, 3, 6, 4), (1, 2, 2, 2), (1, 0, 0, 1), (3, 2, 3, 2), (2, 0, 2, 2), (3, 1, 1, 0)];
    for (n, (home, away, us, them)) in games.into_iter().enumerate() {
        let date = start + Days::new(n as u64 / 2 * 7 + 4);
        let starts = time::moment(site.zone, date.and_time(if n % 2 == 0 { clock(19, 0) } else { clock(20, 15) }));
        let make = Make {
            space_id: Some(town.space[&("Harbour", "Sports Hall")]),
            offering_id: Some(id),
            title: Some(format!("{} v {}", teams[home].1, teams[away].1)),
            teams: Some((teams[home].0, teams[away].0)),
            publish: true,
            ..Make::new(town.activity["Futsal League"], starts)
        };
        let Some(game) = made(sessions::make(tx, actor, site, &make).await)? else { continue };
        if starts < Utc::now() {
            sqlx::query("UPDATE bookings.session SET home_score = $2, away_score = $3 WHERE id = $1").bind(game).bind(us).bind(them).execute(&mut *tx).await?;
            came(tx, game, id).await?;
        }
    }
    Ok(())
}

async fn join(tx: &mut PgConnection, offering: Uuid, team: Uuid, person: Uuid, state: &str) -> Result<()> {
    sqlx::query("INSERT INTO bookings.team_member (id, team_id, offering_id, person_id, state) VALUES ($1, $2, $3, $4, $5)")
        .bind(Uuid::now_v7())
        .bind(team)
        .bind(offering)
        .bind(person)
        .bind(state)
        .execute(tx)
        .await?;
    Ok(())
}

/// The session of an activity at a club that comes after so many others.
async fn coming(tx: &mut PgConnection, town: &Town, club: &str, activity: &str, skip: i64) -> Result<Option<Uuid>> {
    let row: Option<(Uuid,)> = sqlx::query_as(
        "SELECT id FROM bookings.session WHERE activity_id = $1 AND club_id = $2 AND state = 'published' AND starts_at > now() + interval '3 hours' ORDER BY starts_at OFFSET $3 LIMIT 1",
    )
    .bind(town.activity[activity])
    .bind(town.sites[club].id)
    .bind(skip)
    .fetch_optional(tx)
    .await?;
    Ok(row.map(|r| r.0))
}

/// What makes a week look like a real one: something cancelled, cover asked for, holds and requests.
async fn everyday(tx: &mut PgConnection, actor: &By, town: &Town) -> Result<()> {
    let site = &town.sites["Harbour"];
    for (club, activity, skip, coach) in [
        ("Harbour", "Boxing Basics", 0, "Priya Santoro"),
        ("North Shore", "Mat Pilates", 1, "Tobias Fennimore"),
        ("Lakeside", "Strength Hour", 2, "Dario Pell"),
        ("Foundry", "Mat Pilates", 1, "Idris Calder"),
    ] {
        if let Some(id) = coming(tx, town, club, activity, skip).await? {
            sessions::remove_staff(tx, id, town.coach[coach]).await?;
        }
    }
    for (activity, skip, note) in
        [("Masters Swim", 1, "School play that evening. Happy to swap for any morning."), ("Mat Pilates", 1, "Dentist, sorry for the short notice.")]
    {
        if let Some(id) = coming(tx, town, "Harbour", activity, skip).await? {
            sqlx::query(
                "INSERT INTO bookings.cover_request (id, session_id, staff_id, note) SELECT gen_random_uuid(), session_id, id, $2 FROM bookings.session_staff WHERE session_id = $1 AND removed_at IS NULL",
            )
            .bind(id)
            .bind(note)
            .execute(&mut *tx)
            .await?;
        }
    }
    if let Some(id) = coming(tx, town, "Harbour", "Aqua Fit", 1).await? {
        let s = sessions::held(tx, actor, id).await?;
        sessions::call_off(tx, actor, &s, "The small pool is closed for repairs.", None).await?;
    }
    let today = time::today(site.zone);
    for (room, kind, title, day, at, minutes) in [
        ("Main Pool", "upkeep", "Filter service", 1, clock(13, 0), 150),
        ("Sports Hall", "rental", "Quay Road School, sports morning", 2, clock(9, 0), 180),
        ("Sports Hall North", "rental", "Quay Road Badminton Club", 2, clock(18, 0), 120),
        ("Studio 1", "own_use", "Staff meeting", 3, clock(14, 0), 60),
        ("Small Pool", "upkeep", "Water test", 4, clock(13, 0), 30),
    ] {
        let starts = time::moment(site.zone, (today + Days::new(day)).and_time(at));
        let ends = starts + Duration::minutes(minutes);
        let space = town.space[&("Harbour", room)];
        if sessions::space_taken(tx, site, space, Stay { starts, ends, setup: 0, turnover: 0 }, Uuid::nil()).await?.is_none() {
            sqlx::query("INSERT INTO bookings.space_hold (id, space_id, kind, title, starts_at, ends_at) VALUES ($1, $2, $3, $4, $5, $6)")
                .bind(Uuid::now_v7())
                .bind(space)
                .bind(kind)
                .bind(title)
                .bind(starts)
                .bind(ends)
                .execute(&mut *tx)
                .await?;
        }
    }
    rent(tx, town).await?;
    let who: Vec<(Uuid,)> =
        sqlx::query_as("SELECT id FROM people.person WHERE home_club_id = $1 AND birth_date < '1995-01-01' ORDER BY md5(first_name || last_name) LIMIT 3")
            .bind(site.id)
            .fetch_all(&mut *tx)
            .await?;
    for ((person,), (room, purpose, people, day, at, minutes)) in who.into_iter().zip([
        ("Sports Hall", "Birthday party, ten year olds and a lot of balloons", 25, 11, clock(14, 0), 180),
        ("Studio 1", "Choir practice", 18, 9, clock(20, 0), 90),
        ("Ride Room", "Charity ride", 20, 12, clock(8, 0), 120),
    ]) {
        let starts = time::moment(site.zone, (today + Days::new(day)).and_time(at));
        sqlx::query("INSERT INTO bookings.rental_request (id, space_id, person_id, purpose, people, starts_at, ends_at) VALUES ($1, $2, $3, $4, $5, $6, $7)")
            .bind(Uuid::now_v7())
            .bind(town.space[&("Harbour", room)])
            .bind(person)
            .bind(purpose)
            .bind(people)
            .bind(starts)
            .bind(starts + Duration::minutes(minutes))
            .execute(&mut *tx)
            .await?;
    }
    Ok(())
}

/// A school with ten evenings in the hall, and a birthday that is only held so far.
async fn rent(tx: &mut PgConnection, town: &Town) -> Result<()> {
    let site = &town.sites["Harbour"];
    let today = time::today(site.zone);
    // The school that already pays for its teachers, where the demo has it.
    let known: Option<Uuid> = sqlx::query_scalar("SELECT id FROM people.company WHERE name = 'Saltmarsh District School'").fetch_optional(&mut *tx).await?;
    let school = known.unwrap_or_else(Uuid::now_v7);
    if known.is_none() {
        sqlx::query(
            "INSERT INTO people.company (id, name, contact_name, contact_email) VALUES ($1, 'Saltmarsh District School', 'Theo Brandt', 'office@saltmarsh.example.com')",
        )
        .bind(school)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query("UPDATE people.company SET sort = 'school' WHERE id = $1").bind(school).execute(&mut *tx).await?;
    let person: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM people.person WHERE home_club_id = $1 AND birth_date < '1985-01-01' ORDER BY md5(last_name || first_name) LIMIT 1")
            .bind(site.id)
            .fetch_optional(&mut *tx)
            .await?;
    // Who books and signs for the school. Not a member, so nothing else is on their page.
    let wren = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date, home_club_id) VALUES ($1, 'Wren', 'Adair', '1984-05-17', $2)")
        .bind(wren)
        .bind(site.id)
        .execute(&mut *tx)
        .await?;
    // Says that this person is invented too.
    sqlx::query(
        "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id)
         SELECT $1, 'people', 'speaks for the school', '', $2, 1, id FROM platform.import_batch ORDER BY id LIMIT 1",
    )
    .bind(DESK)
    .bind(wren)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'email', 'sport@saltmarsh.example.com', true)")
        .bind(Uuid::now_v7())
        .bind(wren)
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO people.company_contact (id, company_id, person_id, roles) VALUES ($1, $2, $3, '{books,signs,bills}')")
        .bind(Uuid::now_v7())
        .bind(school)
        .bind(wren)
        .execute(&mut *tx)
        .await?;
    let tuesday = (1..=7).map(|n| today + Days::new(n)).find(|d| d.weekday() == chrono::Weekday::Tue).unwrap_or(today);
    let evenings = (0..10).map(|week| (tuesday + Days::new(7 * week), clock(17, 0), 90)).collect();
    for (room, company, person, title, people, until, dates) in [
        ("Sports Hall", Some(school), None, "Winter training", 28, None, evenings),
        ("Studio 1", None, person, "Birthday party", 20, Some(5), vec![(today + Days::new(16), clock(14, 0), 120)]),
    ] {
        if person.or(company).is_none() {
            continue;
        }
        let dates: Vec<NewRentalDate> = dates
            .into_iter()
            .map(|(day, at, minutes)| NewRentalDate {
                space_id: town.space[&("Harbour", room)],
                starts_local: time::write(site.zone, time::moment(site.zone, day.and_time(at))),
                minutes,
            })
            .collect();
        let mut slots = rentals::look(tx, &By::harbor(), site, &dates, Uuid::nil()).await?;
        slots.retain(|s| s.taken.is_none());
        if slots.is_empty() {
            continue;
        }
        let until = until.map(|days| time::span(site.zone, today, today + Days::new(days)).1);
        let agreed = rentals::Agreed {
            club: site.id,
            person,
            company,
            title: title.into(),
            people: Some(people),
            until,
            adult_said: false,
            booked_by: company.map(|_| wren),
        };
        agreed.save(tx, &slots).await?;
    }
    Ok(())
}

/// People in the sessions: as many as the week says, with a waitlist where it is always full.
async fn fill(tx: &mut PgConnection, share: &HashMap<Uuid, i32>) -> Result<()> {
    let all: Vec<(Uuid, Uuid, bool)> = sqlx::query_as(
        "SELECT id, pattern_id, ends_at < now() FROM bookings.session WHERE pattern_id IS NOT NULL AND offering_id IS NULL AND state = 'published' AND starts_at < now() + interval '9 days' ORDER BY starts_at, id",
    )
    .fetch_all(&mut *tx)
    .await?;
    for (id, pattern, past) in all {
        let Some(share) = share.get(&pattern) else { continue };
        // Never two sessions at once, and mostly people from this club.
        sqlx::query(
            "WITH s AS (SELECT s.*, CASE WHEN $2 = 100 THEN s.capacity ELSE greatest(1, s.capacity * ($2 - abs(hashtext(s.id::text)) % 20) / 100) END AS want FROM bookings.session s WHERE id = $1),
             who AS (SELECT p.id, row_number() OVER (ORDER BY p.home_club_id IS DISTINCT FROM s.club_id, hashtext(p.id::text || s.id::text)) AS n, s.want, s.waitlist_size, s.capacity
               FROM s CROSS JOIN people.person p WHERE p.status = 'active' AND p.birth_date < now() - interval '17 years'
                 AND EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id JOIN platform.club c ON c.id = s.club_id
                   WHERE mp.person_id = p.id AND m.state = 'active' AND CASE WHEN EXISTS (SELECT 1 FROM access.plan_access x WHERE x.plan_id = m.plan_id)
                     THEN EXISTS (SELECT 1 FROM access.plan_access x, platform.local(s.starts_at, c.zone_moments, c.zone_offsets) t WHERE x.plan_id = m.plan_id AND (x.every_club OR m.club_id = s.club_id)
                       AND extract(isodow FROM t)::int = ANY(x.days) AND extract(hour FROM t) * 60 + extract(minute FROM t) >= x.opens AND extract(hour FROM t) * 60 + extract(minute FROM t) < x.closes)
                     ELSE m.club_id = s.club_id END)
                 AND NOT EXISTS (SELECT 1 FROM bookings.booking b JOIN bookings.session o ON o.id = b.session_id
                   WHERE b.person_id = p.id AND b.state <> 'cancelled' AND o.starts_at < s.ends_at AND o.ends_at > s.starts_at))
             INSERT INTO bookings.booking (id, session_id, person_id, state, covered_by, waiting_since)
             SELECT gen_random_uuid(), $1, id, CASE WHEN n > want THEN 'waiting' WHEN NOT $3 THEN 'booked' WHEN hashtext(id::text) % 13 = 0 THEN 'no_show' ELSE 'attended' END,
               CASE WHEN n <= want THEN 'membership' END, now() - make_interval(mins => (500 - n)::int)
             FROM who WHERE n <= want OR (NOT $3 AND want = capacity AND n <= want + least(waitlist_size, 1 + abs(hashtext($1::text)) % 5))",
        )
        .bind(id)
        .bind(share)
        .bind(past)
        .execute(&mut *tx)
        .await?;
    }
    // Bikes all over the room, as people choose them.
    sqlx::query(
        "UPDATE bookings.booking b SET spot_id = free.id FROM
           (SELECT b.id, s.id AS session_id, s.space_id, row_number() OVER (PARTITION BY s.id ORDER BY b.person_id) AS n FROM bookings.booking b JOIN bookings.session s ON s.id = b.session_id
              JOIN bookings.activity a ON a.id = s.activity_id WHERE a.picks_spot AND b.state NOT IN ('waiting', 'cancelled')) seated
           JOIN LATERAL (SELECT id, row_number() OVER (ORDER BY hashtext(id::text || seated.session_id::text)) AS n FROM bookings.spot WHERE space_id = seated.space_id) free ON free.n = seated.n
         WHERE b.id = seated.id",
    )
    .execute(tx)
    .await?;
    Ok(())
}

/// Packs and a block, so that each kind of answer at the desk can be seen.
async fn around(tx: &mut PgConnection, town: &Town) -> Result<()> {
    let some: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT p.id FROM people.person p WHERE home_club_id = $1 AND birth_date < now() - interval '20 years'
           AND NOT EXISTS (SELECT 1 FROM memberships.membership_person mp JOIN memberships.membership m ON m.id = mp.membership_id WHERE mp.person_id = p.id AND m.state = 'active')
           AND NOT EXISTS (SELECT 1 FROM people.company_contact WHERE person_id = p.id)
         ORDER BY md5(first_name || last_name) LIMIT 6",
    )
    .bind(town.sites["Harbour"].id)
    .fetch_all(&mut *tx)
    .await?;
    for (n, (person,)) in some.iter().enumerate() {
        sqlx::query("INSERT INTO bookings.pack (id, person_id, entitlement, name, sessions, used, expires_on) VALUES ($1, $2, 'classes', 'Ten classes', 10, $3, platform.today($4) + 90)")
            .bind(Uuid::now_v7())
            .bind(person)
            .bind(n as i32 * 2 % 10)
            .bind(town.sites["Harbour"].id)
            .execute(&mut *tx)
            .await?;
    }
    if let Some((person,)) = some.last() {
        sqlx::query("INSERT INTO people.block (id, person_id, club_id, scope, reason, starts_on, ends_on, made_by) VALUES ($1, $2, $3, '{book}', 'Three classes missed this month. The desk can lift this.', platform.today($3), platform.today($3) + 7, $4)")
            .bind(Uuid::now_v7())
            .bind(person)
            .bind(town.sites["Harbour"].id)
            .bind(json!({ "kind": "staff", "name": "Maya Lund" }))
            .execute(tx)
            .await?;
    }
    Ok(())
}
