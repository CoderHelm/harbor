//! A small club for the front desk's tests: Ada, a grown member, and Leo, a child Ada may sign for.

use harbor::app::App;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{Client, app, with_key, with_person};

pub struct Place {
    pub app: App,
    pub staff: Client,
    pub club: Uuid,
    pub other_club: Uuid,
    pub desk: Uuid,
    pub plan: Uuid,
    pub ada: Uuid,
    pub leo: Uuid,
}

pub const ALLOWED: &[&str] = &[
    "people.read",
    "people.write",
    "audit.read",
    "desk.use",
    "access.manage",
    "documents.read",
    "documents.write",
    "messages.send",
    "webhooks.manage",
    "settings.manage",
    "memberships.except",
];

pub async fn person(db: &PgPool, club: Uuid, first: &str, born: &str) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query("INSERT INTO people.person (id, first_name, last_name, birth_date, home_club_id) VALUES ($1, $2, 'Moss', $3::date, $4)")
        .bind(id)
        .bind(first)
        .bind(born)
        .bind(club)
        .execute(db)
        .await
        .unwrap();
    id
}

/// Something every club sells in its shop, with this much tax in millionths.
pub async fn shop(db: &PgPool, ppm: i32) -> Uuid {
    let (product, code) = (Uuid::now_v7(), format!("shop_{ppm}"));
    for (sql, needs) in [
        ("INSERT INTO billing.tax_category (club_id, code, name) SELECT id, $2, 'Shop' FROM platform.club WHERE $1::uuid IS NOT NULL ON CONFLICT DO NOTHING", true),
        ("INSERT INTO billing.tax_rate (id, club_id, category, name, rate_ppm, starts_on) SELECT gen_random_uuid(), id, $2, 'State', split_part($2, '_', 2)::int, '2020-01-01' FROM platform.club c
           WHERE $1::uuid IS NOT NULL AND NOT EXISTS (SELECT 1 FROM billing.tax_rate WHERE club_id = c.id AND category = $2)", ppm > 0),
        ("INSERT INTO catalog.item (id, kind) SELECT $1, 'retail' WHERE $2::text IS NOT NULL", true),
        ("INSERT INTO catalog.version (id, item_id, number, title, body, origin, written_by, published_by) SELECT gen_random_uuid(), $1, 1, $2, jsonb_build_object('name', $2::text), 'import', '{}', '{}'", true),
        ("INSERT INTO billing.product_account (club_id, product_id, ledger_code, tax_category) SELECT id, $1, 'desk_sales', $2 FROM platform.club", true),
    ] {
        if needs {
            sqlx::query(sql).bind(product).bind(&code).execute(db).await.unwrap();
        }
    }
    product
}

pub async fn email(db: &PgPool, person: Uuid, value: &str) {
    sqlx::query("INSERT INTO people.person_contact (id, person_id, kind, value, is_primary) VALUES ($1, $2, 'email', $3, true)")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(value)
        .execute(db)
        .await
        .unwrap();
}

pub async fn account(db: &PgPool, person: Uuid, club: Uuid) -> Uuid {
    sqlx::query_scalar("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD') ON CONFLICT (person_id, club_id, currency) DO UPDATE SET currency = 'USD' RETURNING id")
        .bind(Uuid::now_v7())
        .bind(person)
        .bind(club)
        .fetch_one(db)
        .await
        .unwrap()
}

/// A membership the payer pays for, that covers these people.
pub async fn member(db: &PgPool, payer: Uuid, people: &[Uuid], club: Uuid, plan: Uuid, state: &str) -> Uuid {
    let (id, account) = (Uuid::now_v7(), account(db, payer, club).await);
    sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on, ends_on) VALUES ($1, $2, $3, $4, $5, '2020-01-01', CASE WHEN $5 = 'ended' THEN current_date - 2 END)")
        .bind(id)
        .bind(account)
        .bind(plan)
        .bind(club)
        .bind(state)
        .execute(db)
        .await
        .unwrap();
    for p in people {
        sqlx::query("INSERT INTO memberships.membership_person (id, membership_id, person_id, starts_on) VALUES ($1, $2, $3, '2020-01-01')")
            .bind(Uuid::now_v7())
            .bind(id)
            .bind(p)
            .execute(db)
            .await
            .unwrap();
    }
    id
}

pub async fn place(pool: PgPool) -> Place {
    place_in(app(pool)).await
}

/// The same club in a Harbor that is there already.
pub async fn place_in(app: App) -> Place {
    let db = &app.pool;
    let clubs = [Uuid::now_v7(), Uuid::now_v7()];
    for (id, name) in clubs.iter().zip(["Tidewater North", "Tidewater South"]) {
        sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, $2, 'America/New_York', 'USD', 'US')")
            .bind(id)
            .bind(name)
            .execute(db)
            .await
            .unwrap();
    }
    let [club, other_club] = clubs;
    let plan = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence, people_covered) VALUES ($1, 'Family', 'monthly', 4)")
        .bind(plan)
        .execute(db)
        .await
        .unwrap();
    let ada = person(db, club, "Ada", "1985-02-03").await;
    let leo = person(db, club, "Leo", &format!("{}-01-02", chrono::Datelike::year(&chrono::Utc::now()) - 10)).await;
    email(db, ada, "ada@example.com").await;
    sqlx::query("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT $1, $2, $3, code, ARRAY['sign_for', 'pay_for'] FROM people.relationship_kind LIMIT 1")
        .bind(Uuid::now_v7())
        .bind(ada)
        .bind(leo)
        .execute(db)
        .await
        .unwrap();
    let staff = with_key(&app, ALLOWED).await;
    let desk = staff.send("POST", "/v1/access/points", Some(json!({ "club_id": club, "name": "Front desk", "kind": "desk" }))).await;
    assert_eq!(desk.status, 201, "{}", desk.body);
    let desk = id(&desk.body);
    let ways = staff.send("PUT", "/v1/desk/pay-methods", Some(json!({ "club_id": club, "methods": ["cash", "on_account", "check"] }))).await;
    assert_eq!(ways.status, 200, "{}", ways.body);
    Place { app, staff, club, other_club, desk, plan, ada, leo }
}

pub fn id(v: &Value) -> Uuid {
    v["id"].as_str().unwrap_or_else(|| panic!("no id in {v}")).parse().unwrap()
}

/// Agrees to sign on a screen, the step before any signature.
pub async fn agrees(phone: &Client) {
    let text = phone.get("/v1/sign").await.body["electronic"].clone();
    if text.is_string() {
        let r = phone.send("POST", "/v1/sign/electronic", Some(json!({ "agreed": true, "text": text }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
}

impl Place {
    /// The same club with a person at the desk, for what a key may not do.
    pub async fn signed_in(&self) -> Place {
        Place { app: self.app.clone(), staff: with_person(&self.app, ALLOWED).await, ..*self }
    }
    pub async fn post(&self, path: &str, body: Value) -> super::Reply {
        let mut c = Client::new(&self.app);
        c.headers.clone_from(&self.staff.headers);
        c.with("idempotency-key", &Uuid::now_v7().to_string()).send("POST", path, Some(body)).await
    }
    pub async fn made(&self, path: &str, body: Value) -> Value {
        let r = self.post(path, body).await;
        assert_eq!(r.status, 201, "{path}: {}", r.body);
        r.body
    }
    pub async fn scan(&self, text: &str) -> Value {
        let r = self.post("/v1/desk/scan", json!({ "club_id": self.club, "point_id": self.desk, "text": text })).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body
    }
    pub async fn one<T>(&self, sql: &'static str) -> T
    where
        T: Send + Unpin + for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
    {
        sqlx::query_scalar(sql).fetch_one(&self.app.pool).await.unwrap()
    }
    /// Publishes a template and gives its id.
    pub async fn template(&self, kind: &str, title: &str, body: &str, questions: Value) -> Uuid {
        let t = self.made("/v1/document-templates", json!({ "name": title, "kind": kind, "title": title, "body": body, "questions": questions })).await;
        let id = id(&t);
        let r = self.if_match(1, "POST", &format!("/v1/document-templates/{id}/publish"), json!({})).await;
        assert_eq!(r.status, 200, "{}", r.body);
        id
    }
    /// The first club writes to people from now on, at any hour.
    pub async fn sends(&self) {
        let links = json!({ "account": "https://example.com/account", "website": "https://example.com" });
        let setup = json!({ "address": "https://harbor.example.com", "links": links, "language": "en", "version": 1 });
        let r = self.staff.send("PUT", "/v1/message-setup", Some(setup)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let r = self.staff.send("PUT", "/v1/message-rules", Some(self.rule())).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    pub fn rule(&self) -> Value {
        json!({ "club_id": self.club, "sends_from": "2020-01-01T00:00:00Z", "quiet_from": "00:00:00", "quiet_until": "00:00:00", "most_a_day": 50, "price_days": 30,
            "postal": "12 Harbor Street, New York, NY 10004", "version": 0 })
    }
    pub async fn if_match(&self, version: i32, method: &str, path: &str, body: Value) -> super::Reply {
        let mut c = Client::new(&self.app);
        c.headers.clone_from(&self.staff.headers);
        let c = c.with("if-match", &format!("\"{version}\"")).with("idempotency-key", &Uuid::now_v7().to_string());
        c.send(method, path, Some(body)).await
    }
}

pub async fn owe(db: &PgPool, account: Uuid, amount: i64) {
    let mut tx = db.begin().await.unwrap();
    let txn = Uuid::now_v7();
    for (code, a, n) in [("receivable", Some(account), amount), ("opening", None, -amount)] {
        sqlx::query("INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor) VALUES ($1, $2, current_date, $3, $4, $5, 'USD', '{}')")
            .bind(Uuid::now_v7())
            .bind(txn)
            .bind(code)
            .bind(a)
            .bind(n)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

/// Asks as somebody in a browser, with a key of its own for each time, and with the version they saw.
pub async fn keyed(who: &Client, path: &str, version: Option<i64>, body: Value) -> super::Reply {
    let mut c = Client::new(&who.app);
    c.headers.clone_from(&who.headers);
    let c = c.with("idempotency-key", &Uuid::now_v7().to_string());
    let c = if let Some(v) = version { c.with("if-match", &format!("\"{v}\"")) } else { c };
    c.send("POST", path, Some(body)).await
}
