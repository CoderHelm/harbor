//! A small club to change things in: two clubs, three plans and a family.

use harbor::app::App;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{Client, Reply, with_person};

pub const NORTH: &str = "10000000-0000-7000-8000-000000000001";
pub const SOUTH: &str = "10000000-0000-7000-8000-000000000002";
/// 49.00 a month, committed for 12 months, 30 days of notice, covers one.
pub const SOLO: &str = "20000000-0000-7000-8000-000000000001";
/// 129.00 a month, no commitment, no notice, covers four.
pub const FAMILY: &str = "20000000-0000-7000-8000-000000000002";
/// 480.00 a year, covers one.
pub const YEARLY: &str = "20000000-0000-7000-8000-000000000003";
pub const ADA: &str = "30000000-0000-7000-8000-000000000001";
pub const BEN: &str = "30000000-0000-7000-8000-000000000002";
pub const CAM: &str = "30000000-0000-7000-8000-000000000003";
/// Nine years old.
pub const DOT: &str = "30000000-0000-7000-8000-000000000004";
pub const EVE: &str = "30000000-0000-7000-8000-000000000005";
pub const STAFF: &str = "40000000-0000-7000-8000-000000000001";

pub struct Club {
    pub app: App,
    pub pool: PgPool,
    pub desk: Client,
}

pub fn day(offset: i64) -> String {
    (chrono::Utc::now().with_timezone(&harbor_core::zone::Zone::of_club("America/New_York")).date_naive() + chrono::Duration::days(offset)).to_string()
}

/// The rule for leaving, or for one kind of freeze, says this too, and always has.
pub async fn ruled(pool: &PgPool, kind: &str, freeze: Option<&str>, more: Value) {
    let done = sqlx::query(
        "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, origin, written_by, published_by)
         SELECT gen_random_uuid(), v.item_id, v.number + 1, v.title, v.body || $3, v.clubs, 'import', v.written_by, v.published_by
         FROM catalog.version v JOIN catalog.item i ON i.id = v.item_id LEFT JOIN memberships.freeze_kind k ON k.item_id::text = v.body ->> 'freeze_kind'
         WHERE i.kind = $1 AND k.code IS NOT DISTINCT FROM $2 AND v.number = (SELECT max(number) FROM catalog.version WHERE item_id = v.item_id)",
    )
    .bind(kind)
    .bind(freeze)
    .bind(more)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(done.rows_affected(), 1);
}

pub async fn open(pool: PgPool) -> Club {
    begun(&pool).await;
    opened(pool).await
}

/// The clubs, the plans and the first members, as the owner of the database puts them there.
pub async fn begun(pool: &PgPool) {
    // A job logs what it could not do and carries on, so a failed test has to show it.
    let _ = tracing_subscriber::fmt().with_test_writer().with_max_level(tracing::Level::ERROR).try_init();
    let sql = format!(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ('{NORTH}', 'Tidewater North', 'America/New_York', 'USD', 'US'), ('{SOUTH}', 'Tidewater South', 'America/New_York', 'USD', 'US');
         INSERT INTO platform.staff_user (id, email, name) VALUES ('{STAFF}', 'kai@example.com', 'Kai Rowe');
         INSERT INTO catalog.plan (id, name, billing_cadence, commitment_months, notice_days, people_covered) VALUES
           ('{SOLO}', 'Solo', 'monthly', 12, 30, 1), ('{FAMILY}', 'Family', 'monthly', NULL, NULL, 4), ('{YEARLY}', 'Solo yearly', 'yearly', NULL, NULL, 1);
         INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES ('{ADA}', 'Ada', 'Moss', '1980-02-03'), ('{BEN}', 'Ben', 'Moss', '1979-05-06'),
           ('{CAM}', 'Cam', 'Reed', '1991-07-08'), ('{DOT}', 'Dot', 'Moss', current_date - interval '9 years'), ('{EVE}', 'Eve', 'Lund', '1966-01-02');
         INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ('50000000-0000-7000-8000-000000000001', '{EVE}', '{NORTH}', 'USD');"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
    // Each plan has a published price, and a member who was brought in long ago.
    for (n, (plan, price)) in [(SOLO, 4900), (FAMILY, 12900), (YEARLY, 48000)].into_iter().enumerate() {
        let sql = format!(
            "INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ('60000000-0000-7000-8000-00000000000{n}', '50000000-0000-7000-8000-000000000001', '{plan}', '{NORTH}', 'active', '2024-01-01');
             INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) VALUES (gen_random_uuid(), '60000000-0000-7000-8000-00000000000{n}', {price}, 'USD', 'imported', '2024-01-01');
             INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on) VALUES (gen_random_uuid(), '60000000-0000-7000-8000-00000000000{n}', '{EVE}', 'holder', '2024-01-01');"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
    }
}

/// The desk of what is there.
pub async fn opened(pool: PgPool) -> Club {
    let app = super::app(pool.clone());
    let desk = with_person(&app, &["people.read", "people.write", "memberships.read", "memberships.sell", "memberships.write", "memberships.except"]).await;
    let c = Club { app, pool, desk };
    for (plan, price) in [(SOLO, 4900), (FAMILY, 12900), (YEARLY, 48000)] {
        c.price(plan, &[], price, -400).await;
    }
    c
}

impl Club {
    /// Puts a version of a record in effect from a day on, as an import does, so nobody has to approve it. The same name twice is the next version.
    pub async fn publish(&self, kind: &str, name: &str, clubs: &[&str], starts: &str, body: Value) -> Uuid {
        let known: Option<(Uuid,)> =
            sqlx::query_as("SELECT item_id FROM catalog.version WHERE title = $1 LIMIT 1").bind(name).fetch_optional(&self.pool).await.unwrap();
        let item = match known {
            Some((id,)) => id,
            None => {
                let id = Uuid::now_v7();
                sqlx::query("INSERT INTO catalog.item (id, kind) VALUES ($1, $2)").bind(id).bind(kind).execute(&self.pool).await.unwrap();
                id
            }
        };
        let (version,): (Uuid,) = sqlx::query_as(
            "INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
             SELECT $1, $2, coalesce(max(number), 0) + 1, $3, $4, $5::uuid[], $6::date, 'import', '[]'::jsonb, '{}'::jsonb FROM catalog.version WHERE item_id = $2 RETURNING id",
        )
        .bind(Uuid::now_v7())
        .bind(item)
        .bind(name)
        .bind(body)
        .bind(clubs)
        .bind(starts)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        version
    }

    /// Publishes the price of a plan, for every club when none is named.
    pub async fn price(&self, plan: &str, clubs: &[&str], amount: i64, starts: i64) -> Uuid {
        let body = json!({ "product": plan, "amount": { "amount_minor": amount, "currency": "USD" } });
        self.publish("price", &format!("Price of {plan} at {clubs:?}"), clubs, &day(starts), body).await
    }

    /// Looks at a sale and then makes it at the price that was shown.
    pub async fn sell(&self, ask: Value) -> Reply {
        let seen = self.desk.send("POST", "/v1/memberships/preview", Some(ask.clone())).await;
        if seen.status != 200 {
            return seen;
        }
        let mut ask = ask;
        ask["shown"] = seen.body["plan_price"].clone();
        let fee = &seen.body["joining_fee"];
        if fee["left_out"] == false {
            ask["shown_joining_fee"] = fee["amount_minor"].clone();
        }
        self.post("/v1/memberships", None, ask).await
    }

    pub async fn post(&self, path: &str, version: Option<i64>, body: Value) -> Reply {
        self.send("POST", path, version, body).await
    }

    pub async fn send(&self, method: &str, path: &str, version: Option<i64>, body: Value) -> Reply {
        let mut c = Client { app: self.app.clone(), headers: self.desk.headers.clone() }.with("idempotency-key", &Uuid::new_v4().to_string());
        if let Some(v) = version {
            c = c.with("if-match", &format!("\"{v}\""));
        }
        c.send(method, path, Some(body)).await
    }

    /// Sells a plan and gives the membership's id.
    pub async fn join(&self, plan: &str, holder: &str, covers: &[&str], starts: i64) -> String {
        let body = json!({ "plan_id": plan, "club_id": NORTH, "holder_id": holder, "covers": covers, "payer_id": holder, "starts_on": day(starts), "reason": "Walked in" });
        let r = self.sell(body).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body["id"].as_str().unwrap().into()
    }

    /// One that began before today, brought in from elsewhere.
    pub async fn old(&self, plan: &str, holder: &str, price: i64, began: i64, committed: Option<i64>) -> String {
        let id = Uuid::now_v7();
        let (account,): (Uuid,) = sqlx::query_as(
            "INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2::uuid, $3::uuid, 'USD') ON CONFLICT (person_id, club_id, currency) DO UPDATE SET currency = excluded.currency RETURNING id",
        )
        .bind(Uuid::now_v7())
        .bind(holder)
        .bind(NORTH)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on, commitment_ends_on) VALUES ($1, $2, $3::uuid, $4::uuid, 'active', $5::date, $6::date)")
            .bind(id)
            .bind(account)
            .bind(plan)
            .bind(NORTH)
            .bind(day(began))
            .bind(committed.map(day))
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO memberships.membership_price_line (id, membership_id, amount_minor, currency, reason, starts_on) VALUES ($1, $2, $3, 'USD', 'imported', $4::date)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(price)
            .bind(day(began))
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO memberships.membership_person (id, membership_id, person_id, role, starts_on) VALUES ($1, $2, $3::uuid, 'holder', $4::date)")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(holder)
            .bind(day(began))
            .execute(&self.pool)
            .await
            .unwrap();
        id.to_string()
    }

    pub async fn read(&self, id: &str) -> Value {
        let r = self.desk.get(&format!("/v1/memberships/{id}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }

    /// Looks at a change and then makes it. Both have to agree.
    pub async fn change(&self, id: &str, change: Value) -> Reply {
        let mut body = change;
        if body.get("reason").is_none() {
            body["reason"] = json!("Asked at the desk");
        }
        let seen = self.desk.send("POST", &format!("/v1/memberships/{id}/changes/preview"), Some(body.clone())).await;
        if seen.status != 200 {
            return seen;
        }
        if !seen.body["plan_price"].is_null() {
            body["shown"] = seen.body["plan_price"].clone();
        }
        let made = self.post(&format!("/v1/memberships/{id}/changes"), seen.body["version"].as_i64(), body).await;
        if made.status == 201 {
            assert_eq!(made.body["on"], seen.body["on"], "the preview said another day");
            assert_eq!(made.body["text"], seen.body["text"], "the preview said something else");
        }
        made
    }

    pub async fn made(&self, id: &str, change: Value) -> Value {
        let r = self.change(id, change).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.body
    }

    pub async fn refused(&self, id: &str, change: Value, says: &str) {
        let r = self.change(id, change).await;
        assert!(r.status.is_client_error(), "{} {}", r.status, r.body);
        assert!(r.body.to_string().contains(says), "{} does not say {says}", r.body);
    }

    pub async fn undo(&self, made: &Value, version: i64) -> Reply {
        self.post(&format!("/v1/membership-changes/{}/undo", made["id"].as_str().unwrap()), Some(version), json!({})).await
    }

    pub async fn settle(&self, days: i64) {
        assert!(
            harbor::memberships::settle::run(&crate::common::program(&self.app).await, chrono::Utc::now() + chrono::Duration::days(days), None).await.unwrap()
        );
    }

    pub async fn row(&self, id: &str) -> (String, Option<String>, i32) {
        sqlx::query_as("SELECT state, ends_on::text, version FROM memberships.membership WHERE id = $1::uuid").bind(id).fetch_one(&self.pool).await.unwrap()
    }

    pub async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_as::<_, (i64,)>(sql).fetch_one(&self.pool).await.unwrap().0
    }
}
