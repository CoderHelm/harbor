#![allow(dead_code, clippy::unwrap_used)]
//! A small club to schedule in: two clubs, two rooms, three instructors and as many people as a test needs.

use chrono::{Duration, NaiveDate, Utc};
use harbor::app::App;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::common::{Client, Reply, app, with_key};

pub struct Town {
    pub app: App,
    pub staff: Client,
    /// In New York and in Denver.
    pub club: Uuid,
    pub other: Uuid,
    pub group: String,
    pub room: String,
    pub second_room: String,
    /// A class of an hour for two people with one waiting, covered by a membership.
    pub class: String,
    pub coaches: Vec<String>,
    pub plan: Uuid,
}

pub fn today() -> NaiveDate {
    harbor::schedule::time::today(harbor::schedule::time::zone("America/New_York").unwrap())
}

/// A day some days from now, at a time on the club's clock.
pub fn at(days: i64, clock: &str) -> String {
    format!("{}T{clock}", today() + Duration::days(days))
}

pub fn id(v: &Value) -> String {
    v["id"].as_str().unwrap_or_else(|| panic!("no id in {v}")).to_string()
}

impl Town {
    pub async fn new(pool: PgPool) -> Self {
        let app = app(pool);
        let staff = with_key(&app, &["schedule.read", "schedule.write", "bookings.write", "people.read", "audit.read"]).await;
        let (club, other, plan) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater Harbour', 'America/New_York', 'USD', 'US'), ($2, 'Tidewater Foundry', 'America/Denver', 'USD', 'US')")
            .bind(club)
            .bind(other)
            .execute(&app.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'One Club', 'monthly')").bind(plan).execute(&app.pool).await.unwrap();
        let mut town = Self {
            app,
            staff,
            club,
            other,
            plan,
            group: String::new(),
            room: String::new(),
            second_room: String::new(),
            class: String::new(),
            coaches: Vec::new(),
        };
        town.group = id(&town.made("/v1/activity-groups", json!({ "name": "Studio" })).await);
        town.room = town.space("Studio 1").await;
        town.second_room = town.space("Studio 2").await;
        town.class = town.activity(json!({ "name": "Row", "capacity": 2, "waitlist_size": 1, "entitlement": "classes" })).await;
        for name in ["Maya", "Omar", "Ines"] {
            let coach = town.made("/v1/instructors", json!({ "name": name, "club_ids": [club, other] })).await;
            town.coaches.push(id(&coach));
        }
        town
    }

    /// The same town, seen by somebody else.
    pub fn new_like(t: &Town, staff: Client) -> Self {
        Self {
            app: t.app.clone(),
            staff,
            group: t.group.clone(),
            room: t.room.clone(),
            second_room: t.second_room.clone(),
            class: t.class.clone(),
            coaches: t.coaches.clone(),
            ..*t
        }
    }

    pub async fn post(&self, path: &str, body: Value) -> Reply {
        self.staff.send("POST", path, Some(body)).await
    }
    /// A post that must work.
    pub async fn made(&self, path: &str, body: Value) -> Value {
        let r = self.post(path, body).await;
        assert!(r.status.is_success(), "{path}: {} {}", r.status, r.body);
        r.body
    }
    /// A post that must be refused with this status. Answers what was said.
    pub async fn refused(&self, path: &str, body: Value, status: u16) -> String {
        let r = self.post(path, body).await;
        assert_eq!(r.status, status, "{path}: {}", r.body);
        r.body["detail"].as_str().unwrap_or_default().to_string()
    }
    pub async fn get(&self, path: &str) -> Value {
        let r = self.staff.get(path).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        r.body
    }
    pub async fn change(&self, method: &str, path: &str, version: &Value, body: Value) -> Reply {
        let mut client = Client::new(&self.app);
        client.headers = self.staff.headers.clone();
        client.with("if-match", &format!("\"{version}\"")).send(method, path, Some(body)).await
    }

    pub async fn space(&self, name: &str) -> String {
        id(&self.made("/v1/spaces", json!({ "club_id": self.club, "kind": "studio", "name": name })).await)
    }
    pub async fn activity(&self, with: Value) -> String {
        let mut body = json!({ "group_id": self.group, "kind": "class", "name": "Class", "minutes": 60, "capacity": 10 });
        for (k, v) in with.as_object().unwrap() {
            body[k] = v.clone();
        }
        id(&self.made("/v1/activities", body).await)
    }
    /// What a session looks like before it is asked for.
    pub fn session(&self, starts: &str, with: Value) -> Value {
        let mut body = json!({ "activity_id": self.class, "club_id": self.club, "starts_local": starts, "publish": true });
        for (k, v) in with.as_object().unwrap() {
            body[k] = v.clone();
        }
        body
    }
    pub async fn add(&self, starts: &str, with: Value) -> Value {
        self.made("/v1/schedule/sessions", self.session(starts, with)).await
    }
    pub async fn read(&self, session: &Value) -> Value {
        self.get(&format!("/v1/schedule/sessions/{}", id(session))).await
    }

    /// People born on a day, with a membership or without.
    pub async fn people(&self, many: i32, born: &str, members: bool) -> Vec<Uuid> {
        let ids: Vec<Uuid> = (0..many).map(|_| Uuid::now_v7()).collect();
        sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date) SELECT id, 'Ada', 'Moss ' || n, $2::text::date FROM unnest($1::uuid[]) WITH ORDINALITY x (id, n)")
            .bind(&ids)
            .bind(born)
            .execute(&self.app.pool)
            .await
            .unwrap();
        if members && many > 0 {
            let (account, membership) = (Uuid::now_v7(), Uuid::now_v7());
            sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')")
                .bind(account)
                .bind(ids[0])
                .bind(self.club)
                .execute(&self.app.pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ($1, $2, $3, $4, 'active', '2020-01-01')",
            )
            .bind(membership)
            .bind(account)
            .bind(self.plan)
            .bind(self.club)
            .execute(&self.app.pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO memberships.membership_person (id, membership_id, person_id, starts_on) SELECT gen_random_uuid(), $1, id, '2020-01-01' FROM unnest($2::uuid[]) id")
                .bind(membership)
                .bind(&ids)
                .execute(&self.app.pool)
                .await
                .unwrap();
        }
        ids
    }
    pub async fn members(&self, many: i32) -> Vec<Uuid> {
        self.people(many, "1990-05-06", true).await
    }

    pub async fn number(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.app.pool).await.unwrap()
    }
    pub async fn sql(&self, sql: &str) -> Result<(), String> {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&self.app.pool).await.map(|_| ()).map_err(|e| e.to_string())
    }
    /// Puts a session into the past, as if the time had gone by.
    pub async fn went_by(&self, session: &Value) {
        let sql = format!(
            "UPDATE bookings.session s SET starts_at = now() - interval '2 hours', ends_at = now() - interval '1 hour', on_date = ((now() - interval '2 hours') AT TIME ZONE c.time_zone)::date
             FROM platform.club c WHERE c.id = s.club_id AND s.id = '{}'",
            id(session)
        );
        self.sql(&sql).await.unwrap();
    }
    pub async fn events(&self, kind: &str) -> Vec<Value> {
        let rows: Vec<(Value,)> =
            sqlx::query_as("SELECT data FROM platform.outbox_event WHERE type = $1 ORDER BY id").bind(kind).fetch_all(&self.app.pool).await.unwrap();
        rows.into_iter().map(|r| r.0).collect()
    }
}

/// How far a moment is from now, in minutes.
pub fn minutes_away(at: &Value) -> i64 {
    (at.as_str().unwrap().parse::<chrono::DateTime<Utc>>().unwrap() - Utc::now()).num_minutes()
}
