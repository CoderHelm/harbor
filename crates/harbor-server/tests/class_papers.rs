//! A class that asks for a paper: whoever signed it books, and whoever has not is told what to sign.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Duration, NaiveDate};
use common::desk::{Place, agrees, id, member, place};
use common::{Client, Reply, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// A club with a waiver, a family that is a member, and a class that asks for it.
struct Pool {
    p: Place,
    coach: Client,
    waiver: Uuid,
    swim: String,
}

fn today() -> NaiveDate {
    harbor::schedule::time::today(harbor::schedule::time::zone("America/New_York").unwrap())
}

impl Pool {
    async fn new(pool: PgPool) -> Self {
        let p = place(pool).await;
        member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
        let waiver = p.template("waiver", "Pool waiver", "I can swim.", json!([])).await;
        let coach = with_person(&p.app, &["schedule.read", "schedule.write", "bookings.write", "people.read", "documents.read", "documents.write"]).await;
        let mut pool = Self { p, coach, waiver, swim: String::new() };
        let group = id(&pool.made("/v1/activity-groups", json!({ "name": "Pool" })).await);
        // However it is written.
        let swim = json!({ "group_id": group, "kind": "class", "name": "Swim", "minutes": 60, "capacity": 10, "document_needed": "pool Waiver" });
        pool.swim = id(&pool.made("/v1/activities", swim).await).to_string();
        pool
    }
    async fn post(&self, path: &str, body: Value) -> Reply {
        let mut c = Client::new(&self.p.app);
        c.headers.clone_from(&self.coach.headers);
        c.with("idempotency-key", &Uuid::now_v7().to_string()).send("POST", path, Some(body)).await
    }
    async fn made(&self, path: &str, body: Value) -> Value {
        let r = self.post(path, body).await;
        assert!(r.status.is_success(), "{path}: {} {}", r.status, r.body);
        r.body
    }
    /// A class so many days from now.
    async fn class(&self, days: i64) -> Value {
        let starts = format!("{}T18:00", today() + Duration::days(days));
        self.made("/v1/schedule/sessions", json!({ "activity_id": self.swim, "club_id": self.p.club, "starts_local": starts, "publish": true })).await
    }
    async fn book(&self, class: &Value, who: Uuid) -> Reply {
        self.post("/v1/bookings", json!({ "session_id": class["id"], "person_id": who })).await
    }
    async fn books(&self, class: &Value, who: Uuid) {
        let r = self.book(class, who).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
    /// Signs on the screen at the desk whatever the link shows, and gives how many papers there were.
    async fn signs(&self, who: Uuid, more: Value) -> usize {
        let mut body = json!({ "address": "https://harbor.example.com", "club_id": self.p.club, "at_desk": true });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let link = self.p.made(&format!("/v1/people/{who}/sign-links"), body).await;
        let screen = Client::new(&self.p.app).with("x-harbor-link", link["url"].as_str().unwrap().split_once("/sign#").unwrap().1);
        agrees(&screen).await;
        let papers = screen.get("/v1/sign").await.body["papers"].as_array().unwrap().clone();
        for paper in &papers {
            let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "Ada Moss", "agreed": true, "may_sign": true });
            let r = screen.send("POST", "/v1/sign", Some(body)).await;
            assert_eq!(r.status, 200, "{}", r.body);
        }
        papers.len()
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_signed_it_books_the_class(pool: PgPool) {
    let t = Pool::new(pool).await;
    t.p.asks_for(json!({ "template_id": t.waiver, "signer": "self", "stops_entry": false })).await;
    let class = t.class(3).await;
    assert_eq!(t.book(&class, t.p.ada).await.status, 422);
    // Both, as Ada signs for the child too.
    assert_eq!(t.signs(t.p.ada, json!({})).await, 2);
    t.books(&class, t.p.ada).await;
    t.books(&class, t.p.leo).await;
}
