//! What Tidewater sells and says. All of it invented, and written the way a club would write it.

use std::collections::HashMap;
use std::pin::Pin;

use chrono::{Datelike, Days, Months, NaiveDate, Utc};
use harbor_core::content::{self, Values};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{Kinds, arrive, by_code, hold, ids_in, image, kind_of, names, photos, title};
use crate::app::App;
use crate::auth::ensure_staff;
use crate::error::{Error, Result};

struct Demo<'a> {
    db: &'a mut PgConnection,
    kinds: Kinds,
    /// Every record and image by the word used for it here.
    ids: HashMap<&'static str, Uuid>,
    writer: Value,
    second: Value,
    today: NaiveDate,
}

fn usd(minor: i64) -> Value {
    json!({ "amount_minor": minor, "currency": "USD" })
}

/// Paragraphs. One that starts with # is a heading, and one that starts with - is a list.
fn text(paragraphs: &[&str]) -> Value {
    paragraphs
        .iter()
        .map(|p| match p.split_once(' ') {
            Some(("#", rest)) => json!({ "type": "heading", "text": [{ "text": rest }] }),
            Some(("-", rest)) => json!({ "type": "list", "items": rest.split(" - ").map(|i| json!([{ "text": i }])).collect::<Vec<_>>() }),
            _ => json!({ "type": "text", "text": [{ "text": p }] }),
        })
        .collect()
}

impl Demo<'_> {
    fn id(&self, word: &str) -> Uuid {
        self.ids[word]
    }
    fn all(&self, words: &[&str]) -> Vec<Uuid> {
        words.iter().map(|w| self.id(w)).collect()
    }

    async fn values(&mut self, kind: &str, values: Value) -> Result<(Values, String)> {
        let kind = kind_of(&self.kinds, kind)?;
        let values = values.as_object().cloned().unwrap_or_default();
        let values = content::shape(kind, &values).map_err(|w| Error::invalid(&w.field, format!("{} in {}: {}", w.field, kind.code, w.message)))?;
        let title = title(kind, &values, &names(self.db, &ids_in(&values)).await?);
        Ok((values, title))
    }

    async fn item(&mut self, word: &'static str, kind: &str) -> Result<Uuid> {
        if let Some(id) = self.ids.get(word) {
            return Ok(*id);
        }
        let id = Uuid::now_v7();
        sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(id).bind(kind).execute(&mut *self.db).await?;
        self.ids.insert(word, id);
        Ok(id)
    }

    /// Something published so many days ago, or to come when that is below zero.
    /// On the heap, as `draft` is, because the lists below call them so often that they would fill the stack.
    fn live(&mut self, word: &'static str, kind: &str, days_ago: i64, values: Value) -> Pin<Box<impl Future<Output = Result<()>>>> {
        Box::pin(async move {
            let id = self.item(word, kind).await?;
            let (values, title) = self.values(kind, values).await?;
            let needs = kind_of(&self.kinds, kind)?.needs_review;
            let number: i32 =
                sqlx::query_scalar("SELECT coalesce(max(number), 0) + 1 FROM catalog.version WHERE item_id = $1").bind(id).fetch_one(&mut *self.db).await?;
            let (version, approval) = (Uuid::now_v7(), needs.then(Uuid::now_v7));
            let written = self.today - Days::new(days_ago.max(2) as u64);
            let starts = if days_ago < 0 { self.today + Days::new(days_ago.unsigned_abs()) } else { written };
            let clubs = content::clubs(&values);
            let body = Value::Object(values);
            if let Some(a) = approval {
                sqlx::query(
                "INSERT INTO catalog.approval (id, item_id, draft_version, approved, body, retires, by, created_at) VALUES ($1, $2, 1, true, $3, false, $4, $5::date + time '15:10')",
            )
            .bind(a)
            .bind(id)
            .bind(&body)
            .bind(&self.second)
            .bind(written)
            .execute(&mut *self.db)
            .await?;
            }
            sqlx::query(
                "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, approval_id, published_by, published_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'harbor', $8, $9, $10, $11::date + time '15:30')",
            )
            .bind(version)
            .bind(id)
            .bind(number)
            .bind(title)
            .bind(body)
            .bind(&clubs)
            .bind(starts)
            .bind(json!([self.writer]))
            .bind(approval)
            .bind(&self.second)
            .bind(written)
            .execute(&mut *self.db)
            .await?;
            sqlx::query(
            "INSERT INTO catalog.due (version_id, club_id, starts_on) SELECT $1, id, $2 FROM platform.club WHERE cardinality($3::uuid[]) = 0 OR id = ANY($3)",
        )
        .bind(version)
        .bind(starts)
        .bind(&clubs)
        .execute(&mut *self.db)
        .await?;
            Ok(())
        })
    }

    /// Something somebody is working on. Of a published record, only what differs is given.
    fn draft(&mut self, word: &'static str, kind: &str, changed: Value) -> Pin<Box<impl Future<Output = Result<()>>>> {
        Box::pin(async move {
            let id = self.item(word, kind).await?;
            let last: Option<(Value, i32)> =
                sqlx::query_as("SELECT body, number FROM catalog.standing_version WHERE item_id = $1 ORDER BY number DESC LIMIT 1")
                    .bind(id)
                    .fetch_optional(&mut *self.db)
                    .await?;
            let mut body = last.as_ref().and_then(|l| l.0.as_object().cloned()).unwrap_or_default();
            body.extend(changed.as_object().cloned().unwrap_or_default());
            let (values, title) = self.values(kind, Value::Object(body)).await?;
            sqlx::query("INSERT INTO catalog.draft (item_id, title, body, based_on, writers) VALUES ($1, $2, $3, $4, $5)")
                .bind(id)
                .bind(title)
                .bind(Value::Object(values))
                .bind(last.map(|l| l.1))
                .bind(json!([self.writer]))
                .execute(&mut *self.db)
                .await?;
            Ok(())
        })
    }

    async fn ask(&mut self, word: &str, note: &str) -> Result<()> {
        let asked = json!({ "by": self.writer, "at": Utc::now() - chrono::Duration::hours(3), "note": note, "draft_version": 1 });
        sqlx::query("UPDATE catalog.draft SET asked = $2 WHERE item_id = $1").bind(self.id(word)).bind(asked).execute(&mut *self.db).await?;
        Ok(())
    }

    async fn answer(&mut self, word: &str, approved: bool, note: Option<&str>) -> Result<()> {
        let draft = hold(self.db, self.id(word), 1).await?;
        sqlx::query("INSERT INTO catalog.approval (id, item_id, draft_version, approved, body, retires, note, by) VALUES ($1, $2, 1, $3, $4, false, $5, $6)")
            .bind(Uuid::now_v7())
            .bind(draft.item_id)
            .bind(approved)
            .bind(Value::Object(draft.body))
            .bind(note)
            .bind(&self.second)
            .execute(&mut *self.db)
            .await?;
        Ok(())
    }
}

/// What the plans cost, by the word for the price and the one for the plan.
const PLAN_PRICES: [(&str, &str, i64); 6] = [
    ("p_all", "all", 18_900),
    ("p_one", "one", 12_900),
    ("p_family", "family", 28_900),
    ("p_offpeak", "offpeak", 7_900),
    ("p_annual", "annual", 189_000),
    ("p_swim", "swim", 14_500),
];

/// The two who write and approve.
async fn staff(db: &mut PgConnection) -> Result<(Value, Value)> {
    let kofi = json!({ "id": ensure_staff(db, "kofi.mensah@tidewater.example.com", "Kofi Mensah").await?, "kind": "staff", "name": "Kofi Mensah" });
    let petra = json!({ "id": ensure_staff(db, "petra.novak@tidewater.example.com", "Petra Novak").await?, "kind": "staff", "name": "Petra Novak" });
    Ok((kofi, petra))
}

/// The clubs and plans that an import brought.
async fn brought(tx: &mut PgConnection) -> Result<HashMap<&'static str, Uuid>> {
    let mut ids = HashMap::new();
    for (word, name) in [("harbour", "Harbour"), ("north", "North Shore"), ("lakeside", "Lakeside"), ("foundry", "Foundry")] {
        let id = sqlx::query_scalar("SELECT id FROM platform.club WHERE name = 'Tidewater ' || $1").bind(name).fetch_one(&mut *tx).await?;
        ids.insert(word, id);
    }
    for (word, name) in
        [("all", "All Clubs"), ("one", "One Club"), ("family", "Family"), ("offpeak", "Off Peak"), ("annual", "Annual"), ("swim", "Junior Swim Team")]
    {
        ids.insert(word, sqlx::query_scalar("SELECT id FROM catalog.plan WHERE name = $1").bind(name).fetch_one(&mut *tx).await?);
    }
    Ok(ids)
}

/// Publishes what the plans cost. Does nothing when any price is published.
pub async fn prices(app: &App) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let begun: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM catalog.standing_version WHERE kind = 'price')").fetch_one(&mut *tx).await?;
    if begun {
        return Ok(());
    }
    let (writer, second) = staff(&mut tx).await?;
    let ids = brought(&mut tx).await?;
    let kinds = by_code(&mut tx).await?;
    let today = super::today(&mut tx, &[]).await?;
    let mut d = Demo { db: &mut tx, kinds, ids, writer, second, today };
    for (word, plan, minor) in PLAN_PRICES {
        d.live(word, "price", 139, json!({ "product": d.id(plan), "amount": usd(minor) })).await?;
    }
    d.live("p_one_foundry", "price", 60, json!({ "product": d.id("one"), "amount": usd(9_900), "clubs": [d.id("foundry")] })).await?;
    super::new_members::tidy(&mut tx).await?;
    Ok(tx.commit().await?)
}

/// Fills an empty content area. Does nothing when there is more in it than an import brought and the plans cost.
pub async fn tidewater(app: &App) -> Result<()> {
    prices(app).await?;
    let mut tx = app.pool.begin().await?;
    let begun: bool =
        sqlx::query_scalar(crate::db::fixed(format!("SELECT EXISTS ({} AND i.kind NOT IN ('plan', 'price'))", super::OWN))).fetch_one(&mut *tx).await?;
    if begun {
        return Ok(());
    }
    let (kofi, petra) = staff(&mut tx).await?;
    let mut ids = brought(&mut tx).await?;
    for (word, plan, _) in PLAN_PRICES {
        let price = "SELECT item_id FROM catalog.standing_version WHERE kind = 'price' AND body ->> 'product' = $1 AND clubs = '{}' LIMIT 1";
        ids.insert(word, sqlx::query_scalar(price).bind(ids[plan].to_string()).fetch_one(&mut *tx).await?);
    }
    for (id, photo) in photos::all() {
        let size = image::whole(photo.bytes)?;
        sqlx::query(
            "INSERT INTO catalog.image (id, name, alt, state, size_bytes, width, height, sizes, added_by) VALUES ($1, $2, $3, 'ready', $4, $5, $6, $7, $8)",
        )
        .bind(id)
        .bind(photo.file)
        .bind(photo.shows)
        .bind(photo.bytes.len() as i64)
        .bind(size.width as i32)
        .bind(size.height as i32)
        .bind(json!([size]))
        .bind(&kofi)
        .execute(&mut *tx)
        .await?;
        ids.insert(photo.word, id);
    }
    let kinds = by_code(&mut tx).await?;
    let today = super::today(&mut tx, &[]).await?;
    let mut d = Demo { db: &mut tx, kinds, ids, writer: kofi, second: petra, today };
    Box::pin(sold(&mut d)).await?;
    Box::pin(rules(&mut d)).await?;
    Box::pin(words(&mut d)).await?;
    Box::pin(under_way(&mut d)).await?;
    members_see(&mut d).await?;
    tx.commit().await?;
    arrive(app).await?;
    Ok(())
}

/// What members see of each activity, and on their first page. Photographs of rooms and of sport, and of no member.
async fn members_see(d: &mut Demo<'_>) -> Result<()> {
    for (activity, word) in [
        ("Row 45", "rowers"),
        ("Ride 45", "bikes"),
        ("Strength Hour", "weights"),
        ("Boxing Basics", "mats"),
        ("Morning Flow", "studio"),
        ("Slow Yoga", "yoga"),
        ("Mat Pilates", "studio"),
        ("Aqua Fit", "pool"),
        ("Family Swim", "hall"),
        ("Masters Swim", "water"),
        ("Learn to Swim", "hall"),
    ] {
        sqlx::query("UPDATE bookings.activity SET member_image_id = $2 WHERE name = $1").bind(activity).bind(d.id(word)).execute(&mut *d.db).await?;
    }
    sqlx::query("INSERT INTO members.look (id, settings) VALUES ($1, $2) ON CONFLICT (club_id) DO NOTHING")
        .bind(Uuid::now_v7())
        .bind(json!({ "picture": d.id("hall"), "coaches": true }))
        .execute(&mut *d.db)
        .await?;
    Ok(())
}

async fn sold(d: &mut Demo<'_>) -> Result<()> {
    for (word, picture, name, about, terms, more) in [
        (
            "all",
            "courts",
            "All Clubs",
            "Every club, every day, with pool and courts.",
            ("monthly", 1, Some(12), 30),
            "Swim at Harbour before work and play tennis at Lakeside on Saturday. One card opens all four clubs.",
        ),
        (
            "one",
            "lockers",
            "One Club",
            "Your home club, every day.",
            ("monthly", 1, None, 30),
            "The whole of the club you join: gym, pool, sauna and every class. You can leave with a month's notice.",
        ),
        (
            "family",
            "water",
            "Family",
            "Two adults and their children at one club.",
            ("monthly", 5, Some(12), 30),
            "Children under twelve swim with a parent, and the holiday camps are half price.",
        ),
        ("offpeak", "studio", "Off Peak", "Weekdays between ten and four.", ("monthly", 1, None, 14), "The quiet hours, for people who can pick their time."),
        ("annual", "court_photo", "Annual", "All clubs, paid once a year.", ("yearly", 1, Some(12), 30), "Twelve months for the price of ten."),
        (
            "swim",
            "hall",
            "Junior Swim Team",
            "Coached swimming three times a week.",
            ("monthly", 1, None, 14),
            "For swimmers of eight to sixteen who can do four lengths. There is a race every other month, for those who want one.",
        ),
    ] {
        let (cadence, covers, stay, notice) = terms;
        let joining = (word == "family").then(|| usd(7_500));
        let values = json!({ "name": name, "description": about, "image": d.id(picture), "joining_fee": joining, "story": text(&[more]), "billing_cadence": cadence,
            "people_covered": covers, "commitment_months": stay, "notice_days": notice, "join_online": word != "swim", "coaching": word == "all" });
        d.live(word, "plan", 140, values).await?;
    }
    let courts = d.all(&["lakeside", "foundry"]);
    for (word, picture, name, about, minutes, people, clubs) in [
        ("lesson", "hall", "Swim lesson, one to one", "Half an hour in the teaching pool with a coach.", 30, 1, None),
        ("training", "weights", "Personal training", "An hour with a coach who knows your plan.", 60, 1, None),
        ("court", "court_photo", "Tennis court", "An indoor court, rackets included.", 60, 4, Some(courts)),
    ] {
        let image = d.id(picture);
        d.live(word, "service", 140, json!({ "name": name, "description": about, "image": image, "minutes": minutes, "people": people, "clubs": clubs }))
            .await?;
    }
    for (word, picture, name, about, sessions, service, days, share) in [
        ("pack10", "weights", "Ten training sessions", "One to one, at times you agree with your coach.", 10, "training", 180, false),
        ("pack5", "pool", "Five swim lessons", "Enough to go from the steps to the deep end.", 5, "lesson", 90, true),
    ] {
        let values = json!({ "name": name, "description": about, "image": d.id(picture), "sessions": sessions, "services": [d.id(service)], "good_for_days": days, "can_share": share });
        d.live(word, "pack", 140, values).await?;
    }
    d.live("goggles", "retail", 140, json!({ "name": "Swim goggles", "description": "Clear or smoked.", "code": "0400000004608", "stock_kept": true })).await?;
    d.live("towel", "retail", 140, json!({ "name": "Towel to take home", "code": "0400000004615", "stock_kept": true })).await?;
    for (word, product, minor) in [
        ("p_lesson", "lesson", 4_500),
        ("p_training", "training", 9_500),
        ("p_court", "court", 4_000),
        ("p_pack10", "pack10", 85_000),
        ("p_pack5", "pack5", 20_000),
        ("p_goggles", "goggles", 1_850),
        ("p_towel", "towel", 2_200),
    ] {
        d.live(word, "price", 139, json!({ "product": d.id(product), "amount": usd(minor) })).await?;
    }
    d.live(
        "senior",
        "offer",
        139,
        json!({ "name": "65 and over", "change": "percent", "percent": 15, "products": d.all(&["all", "one", "annual"]), "min_age": 65 }),
    )
    .await?;
    d.live(
        "company",
        "offer",
        100,
        json!({ "name": "Halyard Works staff", "change": "percent", "percent": 10, "products": d.all(&["all", "one"]), "company": "Halyard Works" }),
    )
    .await?;
    d.live(
        "newyear",
        "offer",
        12,
        json!({ "name": "New year", "change": "percent", "percent": 10, "products": d.all(&["one", "offpeak"]), "member_months_max": 0, "code": "LANTERN",
            "starts_on": d.today - Days::new(12), "ends_on": d.today + Days::new(40) }),
    )
    .await?;
    for (word, name, products, home_only) in
        [("e_all", "Every club", vec!["all", "annual"], false), ("e_one", "The club they joined", vec!["one", "family", "offpeak", "swim"], true)]
    {
        d.live(word, "entitlement", 139, json!({ "name": name, "products": d.all(&products), "home_only": home_only })).await?;
    }
    Ok(())
}

async fn rules(d: &mut Demo<'_>) -> Result<()> {
    // The rules every membership goes by were there before anything was written here.
    let ordinary: Uuid = sqlx::query_scalar("SELECT item_id FROM memberships.freeze_kind WHERE code = 'ordinary'").fetch_one(&mut *d.db).await?;
    let freeze: Uuid = sqlx::query_scalar(
        "SELECT i.id FROM catalog.item i JOIN catalog.version v ON v.item_id = i.id WHERE i.kind = 'freeze_policy' AND v.body ->> 'freeze_kind' = $1 LIMIT 1",
    )
    .bind(ordinary.to_string())
    .fetch_one(&mut *d.db)
    .await?;
    d.ids.insert("freeze", freeze);
    d.live(
        "freeze_annual",
        "freeze_policy",
        139,
        json!({ "name": "Ordinary freeze for Annual", "freeze_kind": ordinary, "products": [d.id("annual")], "counts": true, "days_a_year": 60, "monthly_fee": usd(1_500), "extends_commitment": true }),
    )
    .await?;
    let second = json!({ "name": "Second person", "second_amount": usd(10_000), "second_days": 30 });
    d.live("second", "exception_rule", 139, second).await?;
    Ok(())
}

async fn words(d: &mut Demo<'_>) -> Result<()> {
    let this_year = NaiveDate::from_ymd_opt(d.today.year(), 12, 25).unwrap_or(d.today);
    let holiday = if this_year >= d.today { this_year } else { this_year + Months::new(12) };
    for (word, club, picture, name, about, street, phone, open, close) in [
        (
            "c_harbour",
            "harbour",
            "hall",
            "Tidewater Harbour",
            "Our first club, in the old customs house. A 25 meter pool, two studios and a gym.",
            "12 Quay Road\nTidewater, NY 10004",
            "+1 212 555 0146",
            "06:00",
            "22:00",
        ),
        (
            "c_north",
            "north",
            "rowers",
            "Tidewater North Shore",
            "Down by the ferry. Rowing on the water from April to October.",
            "3 Pilot Lane\nTidewater, NY 10310",
            "+1 718 555 0121",
            "06:00",
            "21:00",
        ),
        (
            "c_lakeside",
            "lakeside",
            "court_photo",
            "Tidewater Lakeside",
            "Six indoor courts and a garden.",
            "480 Lantern Street\nLakeside, IL 60611",
            "+1 312 555 0178",
            "06:30",
            "22:00",
        ),
        (
            "c_foundry",
            "foundry",
            "weights",
            "Tidewater Foundry",
            "Free weights, racks and a studio in the old iron works.",
            "77 Saltbox Way\nFoundry, CO 80202",
            "+1 303 555 0133",
            "05:30",
            "21:30",
        ),
    ] {
        let values = json!({ "name": name, "clubs": [d.id(club)], "image": d.id(picture), "about": text(&[about]), "address": street, "phone": phone,
            "email": format!("{club}@example.com"),
            "hours": [{ "days": ["mon", "tue", "wed", "thu", "fri"], "opens": open, "closes": close }, { "days": ["sat", "sun"], "opens": "08:00", "closes": "20:00" }],
            "other_days": [{ "on": holiday - Days::new(1), "opens": "06:00", "closes": "14:00", "why": "Christmas Eve" }, { "on": holiday, "closed": true, "why": "Christmas Day" }] });
        d.live(word, "club_details", 130, values).await?;
    }
    Ok(())
}

async fn under_way(d: &mut Demo<'_>) -> Result<()> {
    let first = d.today.with_day(1).unwrap_or(d.today);
    let (next, after) = (first + Months::new(1), first + Months::new(2));
    let until = (next - d.today).num_days();
    // Set to come by itself.
    d.live("p_court", "price", -until, json!({ "product": d.id("court"), "amount": usd(4_400) })).await?;
    // Two that go out together.
    d.draft("p_one", "price", json!({ "amount": usd(13_400) })).await?;
    d.draft("p_all", "price", json!({ "amount": usd(19_500) })).await?;
    let release = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.release (id, name, starts_on, created_by) VALUES ($1, 'Prices for the new year', $2, $3)")
        .bind(release)
        .bind(after)
        .bind(&d.writer)
        .execute(&mut *d.db)
        .await?;
    let together = d.all(&["p_one", "p_all"]);
    sqlx::query("UPDATE catalog.draft SET release_id = $1 WHERE item_id = ANY($2)").bind(release).bind(together).execute(&mut *d.db).await?;
    d.ask("p_one", "Five dollars more, as we said in the budget meeting. Foundry keeps its own price.").await?;
    d.answer("p_all", true, None).await?;
    // Waiting, sent back, and half written.
    d.draft("freeze", "freeze_policy", json!({ "days_a_year": 120 })).await?;
    d.ask("freeze", "People with a long injury keep asking for four months.").await?;
    d.draft("student", "offer", json!({ "name": "Students", "change": "percent", "percent": 20, "products": d.all(&["one", "offpeak"]), "max_age": 26 }))
        .await?;
    d.answer("student", false, Some("Everybody of 26 and under would get this, student or not. Can we ask for a code instead?")).await
}
