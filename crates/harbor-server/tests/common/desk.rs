//! A small club for the front desk's tests: Ada, a grown member, and Leo, a child Ada may sign for.

use harbor::app::App;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use super::{Browser, Client, app, with_key, with_person};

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
    has_photo(db, id).await;
    id
}

/// Without one, the desk asks for it before they are checked in.
pub async fn has_photo(db: &PgPool, person: Uuid) {
    let sql = "INSERT INTO people.person_photo (person_id, object_key, content_type) VALUES ($1, 'documents/photos/none', 'image/jpeg') ON CONFLICT DO NOTHING";
    sqlx::query(sql).bind(person).execute(db).await.unwrap();
}

pub async fn no_photo(db: &PgPool, person: Uuid) {
    sqlx::query("DELETE FROM people.person_photo WHERE person_id = $1").bind(person).execute(db).await.unwrap();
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
    let staff = with_person(&app, ALLOWED).await;
    sqlx::query("UPDATE platform.staff_user SET name = 'Jo Ek' WHERE email LIKE 'person-%'").execute(&app.pool).await.unwrap();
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
    /// The same club with somebody else at the desk.
    pub async fn signed_in(&self) -> Place {
        Place { app: self.app.clone(), staff: with_person(&self.app, ALLOWED).await, ..*self }
    }
    /// The same club, asked by a program.
    pub async fn by_key(&self) -> Place {
        Place { app: self.app.clone(), staff: with_key(&self.app, ALLOWED).await, ..*self }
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
    /// Asks for a signature. Only a person can.
    pub async fn asks_for(&self, body: Value) -> Value {
        let staff = with_person(&self.app, &["documents.read", "documents.write", "content.publish"]).await;
        let r = staff.send("POST", "/v1/document-requirements", Some(body)).await;
        assert_eq!(r.status, 201, "{}", r.body);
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
    owe_since(db, account, amount, 10).await;
}

/// The same, put on the account so many days ago by the club's clock.
pub async fn owe_since(db: &PgPool, account: Uuid, amount: i64, days: i32) {
    let mut tx = db.begin().await.unwrap();
    let txn = Uuid::now_v7();
    for (code, a, n) in [("receivable", Some(account), amount), ("opening", None, -amount)] {
        sqlx::query(
            "INSERT INTO billing.ledger_entry (id, txn_id, entry_date, ledger_code, account_id, amount_minor, currency, actor)
             SELECT $1, $2, platform.today(a.club_id) - $7, $3, $4, $5, 'USD', '{}' FROM billing.account a WHERE a.id = $6",
        )
        .bind(Uuid::now_v7())
        .bind(txn)
        .bind(code)
        .bind(a)
        .bind(n)
        .bind(account)
        .bind(days)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
}

/// Moves every visit in time, as a later hour would find them. Visits are only ever added, so this steps around that.
pub async fn entries_at(db: &PgPool, time: &str) {
    let mut tx = db.begin().await.unwrap();
    sqlx::query("SET LOCAL session_replication_role = replica").execute(&mut *tx).await.unwrap();
    let moved = sqlx::raw_sql(sqlx::AssertSqlSafe(format!("UPDATE access.entry SET happened_at = {time}"))).execute(&mut *tx).await.unwrap();
    assert!(moved.rows_affected() > 0);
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

/// Somebody with these permissions, each at these clubs. None is every club.
pub async fn works(p: &Place, name: &str, may: &[(&str, Option<Vec<Uuid>>)]) -> Browser {
    let mut roles = Vec::new();
    for (permission, clubs) in may {
        let role = format!("{permission} only");
        sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ($1, ARRAY[$2]) ON CONFLICT DO NOTHING")
            .bind(&role)
            .bind(permission)
            .execute(&p.app.pool)
            .await
            .unwrap();
        roles.push((role, clubs.clone()));
    }
    let roles: Vec<(&str, Option<Vec<Uuid>>)> = roles.iter().map(|(r, c)| (r.as_str(), c.clone())).collect();
    Browser::staff(&p.app, &format!("{name}@example.com"), &roles).await
}
