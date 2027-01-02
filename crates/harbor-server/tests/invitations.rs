#![allow(dead_code, clippy::unwrap_used)]

//! The invitation to a password account: whether it was sent, how long it works, and sending it again.

mod common;

use common::provider::{Provider, trip, with_passwords};
use common::{Browser, Reply, app, with_key};
use harbor::app::App;
use harbor::directory::{Answer, Trouble, TroubleKind};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Club {
    app: App,
    passwords: Provider,
    grace: Browser,
}

impl Club {
    async fn open(pool: PgPool) -> Self {
        let passwords = Provider::start().await;
        let app = with_passwords(app(pool), &passwords);
        let grace = Browser::new(&app);
        assert_eq!(trip(&grace, &passwords, "sign_in", Some("password")).await.status, 200);
        Self { app, passwords, grace }
    }

    async fn sql(&self, sql: &str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string())).execute(&self.app.pool).await.unwrap();
    }

    async fn invite(&self, name: &str, role: &str) -> Uuid {
        let role: Uuid = sqlx::query_scalar("SELECT id FROM platform.role WHERE name = $1").bind(role).fetch_one(&self.app.pool).await.unwrap();
        let body = json!({ "name": name, "email": format!("{}@tidewater.example.com", name.to_lowercase()), "way": "password", "roles": [{ "role_id": role, "clubs": null }] });
        let r = self.grace.post("/v1/staff", body).await;
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.body["invitation"]["state"], "sending");
        r.body["id"].as_str().unwrap().parse().unwrap()
    }

    /// What AWS says of the last one.
    async fn answered(&self, id: Uuid, trouble: Option<&str>) {
        self.answered_until(id, trouble, None).await;
    }

    async fn answered_until(&self, id: Uuid, trouble: Option<&str>, after: Option<chrono::DateTime<chrono::Utc>>) {
        let asked: Uuid = sqlx::query_scalar("SELECT asked FROM platform.staff_user WHERE id = $1").bind(id).fetch_one(&self.app.pool).await.unwrap();
        let answer = Answer { trouble: trouble.map(|text| Trouble { kind: TroubleKind::Setup, text: text.into(), after }), ..Answer::default() };
        self.app.files.put(&format!("directory/answers/{asked}.json"), serde_json::to_vec(&answer).unwrap()).await.unwrap();
    }

    async fn now(&self, id: Uuid) -> Value {
        self.grace.get(&format!("/v1/staff/{id}")).await.body
    }

    async fn again(&self, by: &Browser, id: Uuid) -> Reply {
        by.post(&format!("/v1/staff/{id}/invitation"), json!({})).await
    }
}

fn refused(r: &Reply, status: u16, part: &str) {
    assert!(r.status == status && r.body["detail"].as_str().unwrap_or_default().contains(part), "{} {}", r.status, r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_invitation_is_sent_again_until_they_come_in(pool: PgPool) {
    let c = Club::open(pool).await;
    let ben = c.invite("Ben", "Front desk").await;
    let counted = "2030-01-31T09:00:00Z";
    c.answered_until(ben, Some("The invitation was not sent. Today's are used up."), counted.parse().ok()).await;
    let now = c.now(ben).await;
    assert_eq!((&now["invitation"]["state"], &now["invitation"]["sent_at"]), (&json!("not_sent"), &Value::Null));
    assert!(now["problem"].as_str().unwrap().contains("used up"));
    assert_eq!(now["invitation"]["again_after"], counted);

    let r = c.again(&c.grace, ben).await;
    assert_eq!((r.status.as_u16(), &r.body["invitation"]["state"], &r.body["problem"]), (202, &json!("sending"), &Value::Null), "{}", r.body);
    c.answered(ben, None).await;
    let now = c.now(ben).await;
    assert_eq!((&now["invitation"]["state"], &now["problem"]), (&json!("sent"), &Value::Null));
    assert_eq!(now["invitation"]["again_after"], Value::Null);
    let at = |field: &str| now["invitation"][field].as_str().unwrap().parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    assert_eq!((at("works_until") - at("sent_at")).num_days(), 7);
    assert!((chrono::Utc::now() - at("sent_at")).num_minutes() < 2);

    // After the seven days it says so, and can be sent again.
    c.sql("UPDATE platform.staff_user SET invitation_sent_at = now() - interval '8 days' WHERE name = 'Ben'").await;
    assert_eq!(c.now(ben).await["invitation"]["state"], "ended");
    assert_eq!(c.again(&c.grace, ben).await.status, 202);
    // One that fails leaves the day of the one before it.
    c.answered(ben, Some("AWS is busy.")).await;
    let now = c.now(ben).await;
    assert_eq!(now["invitation"]["state"], "not_sent");
    assert!(now["invitation"]["sent_at"].is_string());

    let seen = c.grace.get("/v1/audit-log").await.body.to_string();
    assert_eq!(seen.matches("staff.invited_again").count(), 2, "{seen}");

    // Somebody who came in needs none, and the trouble with it is over.
    c.passwords.person(json!({ "sub": "p-ben", "email": "ben@tidewater.example.com", "name": "Ben" }));
    assert_eq!(trip(&Browser::new(&c.app), &c.passwords, "sign_in", Some("password")).await.status, 200);
    let now = c.now(ben).await;
    assert_eq!((&now["invitation"], &now["problem"]), (&Value::Null, &Value::Null));
    refused(&c.again(&c.grace, ben).await, 409, "already signed in");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_goes_out_once_at_a_time_and_three_times_an_hour(pool: PgPool) {
    let c = Club::open(pool).await;
    let ben = c.invite("Ben", "Front desk").await;
    c.answered(ben, None).await;
    for _ in 0..3 {
        assert_eq!(c.again(&c.grace, ben).await.status, 202);
        // Nobody has answered yet.
        c.sql("UPDATE platform.staff_user SET updated_at = now() WHERE name = 'Ben'").await;
        let asked: Uuid = sqlx::query_scalar("SELECT asked FROM platform.staff_user WHERE id = $1").bind(ben).fetch_one(&c.app.pool).await.unwrap();
        c.app.files.remove(&format!("directory/answers/{asked}.json")).await.unwrap();
        refused(&c.again(&c.grace, ben).await, 409, "still on its way");
        c.answered(ben, None).await;
    }
    refused(&c.again(&c.grace, ben).await, 409, "three times within an hour");
    // That is for each person.
    let iris = c.invite("Iris", "Front desk").await;
    c.answered(iris, None).await;
    assert_eq!(c.again(&c.grace, iris).await.status, 202);
    c.sql("UPDATE platform.staff_user SET invitation_tries = ARRAY(SELECT t - interval '1 hour' FROM unnest(invitation_tries) t)").await;
    assert_eq!(c.again(&c.grace, ben).await.status, 202);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_answers_and_harbor_says_that_it_cannot_tell(pool: PgPool) {
    let c = Club::open(pool).await;
    let ben = c.invite("Ben", "Front desk").await;
    let asked: Uuid = sqlx::query_scalar("SELECT asked FROM platform.staff_user WHERE id = $1").bind(ben).fetch_one(&c.app.pool).await.unwrap();
    c.app.files.remove(&format!("directory/answers/{asked}.json")).await.unwrap();
    assert_eq!(c.now(ben).await["invitation"]["state"], "sending");
    c.sql("UPDATE platform.staff_user SET updated_at = now() - interval '6 minutes' WHERE name = 'Ben'").await;
    let now = c.now(ben).await;
    assert_eq!(now["invitation"]["state"], "not_sent");
    assert!(now["problem"].as_str().unwrap().starts_with("We could not tell whether the invitation was sent."));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_may_send_it_and_to_whom(pool: PgPool) {
    let c = Club::open(pool).await;
    let ben = c.invite("Ben", "Administrator").await;
    c.answered(ben, None).await;

    // A key never does, also where it holds all that the person does.
    c.sql("INSERT INTO platform.role (name, permissions) VALUES ('Helper', '{staff.manage}')").await;
    let holly = c.invite("Holly", "Helper").await;
    c.answered(holly, None).await;
    let key = with_key(&c.app, &["staff.manage"]).await;
    let r = key.with("idempotency-key", "one").send("POST", &format!("/v1/staff/{holly}/invitation"), None).await;
    refused(&r, 403, "A key cannot");
    assert_eq!(c.again(&c.grace, holly).await.status, 202);

    c.sql("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    let r = c.again(&c.grace, ben).await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")));
    c.sql("UPDATE platform.staff_session SET proved_at = now()").await;

    // Somebody with less than an administrator invites no administrator.
    let cleo = c.invite("Cleo", "Club manager").await;
    c.passwords.person(json!({ "sub": "p-cleo", "email": "cleo@tidewater.example.com", "name": "Cleo" }));
    let hers = Browser::new(&c.app);
    assert_eq!(trip(&hers, &c.passwords, "sign_in", Some("password")).await.status, 200);
    assert_eq!(c.again(&hers, ben).await.status, 403);

    // An invitation from before the day was written down has none, and can be sent again.
    c.sql("UPDATE platform.staff_user SET asked = NULL, invitation_asked = NULL, invitation_sent_at = NULL, problem = NULL WHERE name = 'Ben'").await;
    let now = c.now(ben).await;
    assert_eq!((&now["invitation"]["state"], &now["invitation"]["sent_at"], &now["invitation"]["works_until"]), (&json!("sent"), &Value::Null, &Value::Null));
    c.sql("UPDATE platform.staff_user SET disabled_at = now() WHERE name = 'Ben'").await;
    refused(&c.again(&c.grace, ben).await, 409, "turned off");
    c.sql("UPDATE platform.staff_user SET disabled_at = NULL, invited_to = gen_random_uuid()::text WHERE name = 'Ben'").await;
    assert_eq!(c.now(ben).await["invitation"], Value::Null);
    refused(&c.again(&c.grace, ben).await, 409, "don't sign in with a password");
    let _ = cleo;
}
