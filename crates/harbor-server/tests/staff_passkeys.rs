//! Passkeys of staff whose directory does not say when it asked who they are.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::atomic::Ordering;

use common::phone::{Phone, SEEN, TOUCHED};
use common::provider::{CLIENT, HOME, Provider, SECRET, trip};
use common::{Browser, Reply, app};
use harbor::app::App;
use serde_json::{Value, json};
use sqlx::PgPool;

const HOST: &str = "harbor.example.com";

struct Place {
    app: App,
    /// Came in with a one time link, which proves who she is.
    ada: Browser,
    /// Came in with a directory that says nothing about when.
    grace: Browser,
    grace_id: String,
    provider: Provider,
    way: String,
}

impl Place {
    async fn new(pool: PgPool) -> Self {
        let app = app(pool);
        let provider = Provider::start().await;
        let ada = Browser::staff(&app, "ada@example.com", &[]).await;
        let added = json!({ "kind": "openid", "name": "Tidewater", "issuer": provider.issuer, "client_id": CLIENT, "client_secret": SECRET, "address": HOME,
            "domains": ["tidewater.example.com"], "groups_claim": "groups" });
        let added = ada.post("/v1/sign-in/providers", added).await;
        assert_eq!(added.status, 201, "{}", added.body);
        let way = added.body["id"].as_str().unwrap().to_string();
        provider.person(json!({ "sub": "u-ada", "email": "ada@tidewater.example.com" }));
        assert_eq!(trip(&ada, &provider, "try", Some(&way)).await.status, 200);
        assert_eq!(ada.post(&format!("/v1/sign-in/providers/{way}/on"), json!({})).await.status, 200);
        provider.person(json!({ "auth_time": null }));
        let grace = Browser::new(&app);
        assert_eq!(trip(&grace, &provider, "sign_in", Some(&way)).await.status, 200);
        sqlx::query("INSERT INTO platform.role_grant (staff_user_id, role_id) SELECT u.id, r.id FROM platform.staff_user u, platform.role r WHERE u.email = 'grace@tidewater.example.com' AND r.everything")
            .execute(&app.pool).await.unwrap();
        let grace_id = grace.get("/v1/session").await.body["id"].as_str().unwrap().to_string();
        Place { app, ada, grace, grace_id, provider, way }
    }

    async fn run(&self, sql: &'static str) {
        sqlx::query(sql).execute(&self.app.pool).await.unwrap();
    }
}

async fn ask(b: &Browser, purpose: &str) -> Reply {
    b.post("/v1/session/passkeys/ask", json!({ "purpose": purpose, "address": HOME })).await
}

async fn options(b: &Browser, purpose: &str) -> Value {
    let r = ask(b, purpose).await;
    assert_eq!(r.status, 200, "{}", r.body);
    r.body["options"].clone()
}

async fn answer(b: &Browser, path: &str, said: Value) -> Reply {
    b.post(path, json!({ "answer": said, "address": HOME })).await
}
const ADD: &str = "/v1/session/passkeys";
const PROVE: &str = "/v1/session/passkeys/prove";

async fn add(b: &Browser, phone: &Phone) -> Value {
    let r = answer(b, ADD, phone.create(&options(b, "add").await, HOME, HOST, SEEN)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    r.body
}

async fn prove(b: &Browser, phone: &Phone) -> Reply {
    answer(b, PROVE, phone.get(&options(b, "prove").await, HOME, HOST, SEEN)).await
}

/// Whether the most serious actions are open.
async fn trusted(b: &Browser) -> bool {
    let r = b.post("/v1/exports", json!({})).await;
    assert!(r.status.is_success() || r.body["type"] == "prove_again", "{}", r.body);
    r.status.is_success()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_directory_that_does_not_say_when_opens_harbor_and_nothing_serious(pool: PgPool) {
    let p = Place::new(pool).await;
    assert_eq!(p.grace.get("/v1/people").await.status, 200);
    assert!(!trusted(&p.grace).await);
    // Neither does showing it again, though that opens a locked screen.
    assert_eq!(p.grace.post("/v1/session/lock", json!({})).await.status, 204);
    assert_eq!(p.grace.get("/v1/session").await.body["type"], "locked");
    assert_eq!(trip(&p.grace, &p.provider, "again", None).await.status, 200);
    assert_eq!(p.grace.get("/v1/people").await.status, 200);
    assert!(!trusted(&p.grace).await);
    let me = p.grace.get("/v1/session").await.body;
    assert_eq!((&me["proved_until"], &me["proves_by"]), (&Value::Null, &json!([])));

    // Google may send a time, and it may be an old one. That never keeps anybody out of their own screen.
    p.run("UPDATE platform.sign_in_provider SET kind = 'google'").await;
    p.provider.person(json!({ "auth_time": chrono::Utc::now().timestamp() - 3600, "hd": "tidewater.example.com" }));
    assert_eq!(trip(&p.grace, &p.provider, "again", None).await.status, 200);
    assert!(!trusted(&p.grace).await);
    assert_eq!(p.grace.get("/v1/session").await.body["proves_by"], json!([]));

    // One that says it is trusted, and is asked again when it was too long ago.
    p.run("UPDATE platform.sign_in_provider SET kind = 'openid'").await;
    p.provider.person(json!({}));
    assert_eq!(trip(&p.grace, &p.provider, "again", None).await.status, 200);
    assert!(trusted(&p.grace).await);
    assert_eq!(p.grace.get("/v1/session").await.body["proves_by"], json!(["sign_in"]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_first_passkey_waits_a_day_and_everybody_who_should_know_reads_it(pool: PgPool) {
    let p = Place::new(pool).await;
    let phone = Phone::new();
    let made = add(&p.grace, &phone).await;
    assert_eq!(made["counts"], json!(false));
    let hours = (made["counts_from"].as_str().unwrap().parse::<chrono::DateTime<chrono::Utc>>().unwrap() - chrono::Utc::now()).num_minutes();
    assert!((23 * 60..=24 * 60).contains(&hours), "{hours}");
    assert_eq!(ask(&p.grace, "prove").await.status, 409);
    let own = p.grace.get("/v1/session").await.body;
    assert_eq!((&own["passkeys_waiting"][0]["own"], &own["passkey_from"]), (&json!(true), &made["counts_from"]));
    let told = p.ada.get("/v1/session").await.body["passkeys_waiting"].clone();
    assert_eq!((&told[0]["staff_id"], &told[0]["own"], &told[1]), (&json!(p.grace_id), &json!(false), &Value::Null));
    let list = p.ada.get("/v1/staff-passkeys").await.body;
    assert_eq!((&list[0]["name"], &list[0]["device"]), (&told[0]["name"], &told[0]["device"]));
    // Somebody at the desk has nothing to do with it.
    let ben = Browser::staff(&p.app, "ben@example.com", &[("Front desk", None)]).await;
    assert_eq!(ben.get("/v1/session").await.body["passkeys_waiting"], json!([]));
    for path in [format!("/v1/staff/{}/passkeys", p.grace_id), "/v1/staff-passkeys".into()] {
        assert_eq!(ben.get(&path).await.status, 403);
    }

    // Nobody lets their own count sooner, and nobody does it without showing who they are.
    let allow = format!("/v1/staff/{}/passkeys/{}/allow", p.grace_id, made["id"].as_str().unwrap());
    assert_eq!(p.grace.post(&allow, json!({})).await.body["type"], "prove_again");
    p.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes' WHERE identity_id IS NULL").await;
    assert_eq!(p.ada.post(&allow, json!({})).await.body["type"], "prove_again");
    p.run("UPDATE platform.staff_session SET proved_at = now() WHERE identity_id IS NULL").await;
    let allowed = p.ada.post(&allow, json!({})).await;
    assert_eq!((allowed.status.as_u16(), &allowed.body[0]["counts"], &allowed.body[0]["allowed_by"]), (200, &json!(true), &json!("ada")));
    assert_eq!(p.ada.get("/v1/session").await.body["passkeys_waiting"], json!([]));
    assert_eq!(p.grace.get("/v1/session").await.body["proves_by"], json!(["passkey"]));

    let before = p.grace.token();
    assert_eq!(prove(&p.grace, &phone).await.status, 204);
    assert_ne!(p.grace.token(), before, "a token that was copied before is worth nothing");
    assert!(trusted(&p.grace).await);
    // A second one, added after that, counts at once. Not for herself either could she have allowed the first.
    let second = add(&p.grace, &Phone::new()).await;
    assert_eq!(second["counts"], json!(true));
    let own = format!("/v1/staff/{}/passkeys/{}/allow", p.grace_id, second["id"].as_str().unwrap());
    assert_eq!(p.grace.post(&own, json!({})).await.status, 409);
    let done = p.ada.get("/v1/audit-log?limit=50").await.body.to_string();
    for action in ["staff.passkey_added", "staff.passkey_allowed", "session.proved_again"] {
        assert!(done.contains(action), "{action}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_administrator_of_many_clubs_reads_how_many_wait(pool: PgPool) {
    let p = Place::new(pool).await;
    add(&p.grace, &Phone::new()).await;
    p.run("WITH u AS (INSERT INTO platform.staff_user (id, email, name) SELECT gen_random_uuid(), 'person' || n || '@example.com', 'Person ' || n FROM generate_series(1, 300) n RETURNING id)
           INSERT INTO platform.staff_passkey (id, staff_user_id, credential_id, passkey, address, device, counts_from) SELECT gen_random_uuid(), id, id::text, '{}', 'https://harbor.example.com', 'Safari on Mac', now() + interval '1 day' FROM u").await;
    let me = p.grace.get("/v1/session").await.body;
    assert_eq!(
        (me["passkeys_waiting"].as_array().unwrap().len(), &me["passkeys_waiting_count"], &me["passkeys_waiting"][0]["own"]),
        (25, &json!(301), &json!(true))
    );
    assert_eq!(p.ada.get("/v1/staff-passkeys").await.body.as_array().unwrap().len(), 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_day_later_it_counts_by_itself(pool: PgPool) {
    let p = Place::new(pool).await;
    let phone = Phone::new();
    add(&p.grace, &phone).await;
    p.run("UPDATE platform.staff_passkey SET counts_from = now() + interval '1 minute'").await;
    assert_eq!(ask(&p.grace, "prove").await.status, 409);
    p.run("UPDATE platform.staff_passkey SET counts_from = now() - interval '1 second'").await;
    assert_eq!(prove(&p.grace, &phone).await.status, 204);
    assert!(trusted(&p.grace).await);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_can_show_who_they_are_has_to(pool: PgPool) {
    let p = Place::new(pool).await;
    // Right after a real sign in it counts at once.
    assert_eq!(add(&p.ada, &Phone::new()).await["counts"], json!(true));
    // Later, with a way to show it, there is no waiting instead of showing it.
    p.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(ask(&p.ada, "add").await.body["type"], "prove_again");
    p.provider.person(json!({ "auth_time": chrono::Utc::now().timestamp() - 3600 }));
    let old = Browser::new(&p.app);
    assert_eq!(trip(&old, &p.provider, "sign_in", Some(&p.way)).await.status, 200);
    assert_eq!(ask(&old, "add").await.body["type"], "prove_again");
    // Neither when the time ran out between the question and the answer.
    p.run("UPDATE platform.staff_session SET proved_at = now()").await;
    let (phone, question) = (Phone::new(), options(&p.ada, "add").await);
    p.run("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").await;
    assert_eq!(answer(&p.ada, ADD, phone.create(&question, HOME, HOST, SEEN)).await.body["type"], "prove_again");
    // A key is nobody.
    let key = common::with_key(&p.app, harbor::auth::PERMISSIONS).await;
    assert_eq!(key.send("POST", "/v1/session/passkeys/ask", Some(json!({ "purpose": "add", "address": HOME }))).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_false_answer_is_refused_and_a_question_is_answered_once(pool: PgPool) {
    let p = Place::new(pool).await;
    let phone = Phone::new();
    let old = options(&p.grace, "add").await;
    let made = [
        phone.create(&options(&p.grace, "add").await, "https://harbor.example.org", HOST, SEEN),
        phone.create(&options(&p.grace, "add").await, HOME, "example.org", SEEN),
        phone.create(&options(&p.grace, "add").await, HOME, HOST, TOUCHED),
        phone.create(&old, HOME, HOST, SEEN),
    ];
    for bad in made {
        assert_eq!(answer(&p.grace, ADD, bad.clone()).await.status, 403, "{bad}");
    }
    add(&p.grace, &phone).await;
    // The same one twice, also for somebody else.
    let again = phone.create(&options(&p.ada, "add").await, HOME, HOST, SEEN);
    assert_eq!(answer(&p.ada, ADD, again).await.status, 409);
    p.run("UPDATE platform.staff_passkey SET counts_from = now()").await;

    let thief = Phone::new();
    add(&p.ada, &thief).await;
    let theirs = options(&p.ada, "prove").await;
    let mut borrowed: Value = thief.get(&options(&p.grace, "prove").await, HOME, HOST, SEEN);
    let used = phone.get(&theirs, HOME, HOST, SEEN);
    borrowed["id"] = used["id"].clone();
    borrowed["rawId"] = used["rawId"].clone();
    for (what, bad) in [("another person's question", phone.get(&theirs, HOME, HOST, SEEN)), ("another key with the same id", borrowed)] {
        assert_eq!(answer(&p.grace, PROVE, bad).await.status, 403, "{what}");
    }
    for (what, by, origin, host, flags) in [
        ("a false address", &phone, "https://harbor.example.org", HOST, SEEN),
        ("another host", &phone, HOME, "example.org", SEEN),
        ("nobody showed who they are", &phone, HOME, HOST, TOUCHED),
        ("another person's passkey", &thief, HOME, HOST, SEEN),
    ] {
        let bad = by.get(&options(&p.grace, "prove").await, origin, host, flags);
        assert_eq!(answer(&p.grace, PROVE, bad).await.status, 403, "{what}");
        // The question is used up, so the right answer to it comes too late.
    }
    // An answer to the question for a new one, and one that is too late.
    let question = options(&p.grace, "add").await;
    assert_eq!(answer(&p.grace, PROVE, phone.get(&question, HOME, HOST, SEEN)).await.status, 403);
    let question = options(&p.grace, "prove").await;
    p.run("UPDATE platform.staff_session SET passkey_question = jsonb_set(passkey_question, '{until}', '1') WHERE passkey_question IS NOT NULL").await;
    assert_eq!(answer(&p.grace, PROVE, phone.get(&question, HOME, HOST, SEEN)).await.status, 403);
    assert!(!trusted(&p.grace).await);

    let question = options(&p.grace, "prove").await;
    let good = phone.get(&question, HOME, HOST, SEEN);
    assert_eq!(answer(&p.grace, PROVE, good.clone()).await.status, 204);
    assert_eq!(answer(&p.grace, PROVE, good).await.status, 403);
    // A phone that counts backwards is a copy.
    phone.count.store(1, Ordering::SeqCst);
    assert_eq!(prove(&p.grace, &phone).await.status, 403);
    // Nothing opens a screen that is locked but the way they came in.
    phone.count.store(100, Ordering::SeqCst);
    assert_eq!(p.grace.post("/v1/session/lock", json!({})).await.status, 204);
    assert_eq!(ask(&p.grace, "prove").await.body["type"], "locked");
}

/// It is refused in the same words as any other, says nothing about how Harbor reads it, and uses up the question.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_cannot_be_read_is_a_wrong_answer(pool: PgPool) {
    let p = Place::new(pool).await;
    let phone = Phone::new();
    add(&p.grace, &phone).await;
    p.run("UPDATE platform.staff_passkey SET counts_from = now()").await;
    for (purpose, path) in [("add", ADD), ("prove", PROVE)] {
        let good = async |b: &Browser| {
            let asked = options(b, purpose).await;
            if purpose == "add" { Phone::new().create(&asked, HOME, HOST, SEEN) } else { phone.get(&asked, HOME, HOST, SEEN) }
        };
        // Without it nobody with a passkey is asked to add another one.
        p.run("UPDATE platform.staff_session SET proved_at = now()").await;
        let whole = json!({ "answer": good(&p.grace).await, "address": HOME });
        let with = |name: &str, value: Value| {
            let mut body = whole.clone();
            body["answer"][name] = value;
            body
        };
        for (what, bad) in [
            ("nothing in it", json!({ "answer": {}, "address": HOME })),
            ("a text, as it was sent before", json!({ "answer": whole["answer"].to_string(), "address": HOME })),
            ("no answer", json!({ "address": HOME })),
            ("no address", json!({ "answer": whole["answer"] })),
            ("a list", json!([])),
            ("not base64", with("rawId", json!("***"))),
            ("too long", with("more", json!("a".repeat(20_000)))),
        ] {
            let right = good(&p.grace).await;
            let r = p.grace.post(path, bad).await;
            assert_eq!(
                (r.status.as_u16(), &r.body["type"], &r.body["detail"]),
                (403, &json!("refused"), &json!("That passkey didn't work. Try again.")),
                "{path}: {what}"
            );
            // The right answer to that question comes too late.
            assert_eq!(answer(&p.grace, path, right).await.status, 403, "{path}: after {what}");
        }
        // A whole one is taken, so nothing above was refused for another reason.
        let right = good(&p.grace).await;
        assert!(answer(&p.grace, path, right).await.status.is_success(), "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn one_that_waits_is_taken_away_by_whoever_sees_it(pool: PgPool) {
    let p = Place::new(pool).await;
    let id = add(&p.grace, &Phone::new()).await["id"].as_str().unwrap().to_string();
    p.run("UPDATE platform.staff_session SET proved_at = NULL").await;
    let path = format!("/v1/staff/{}/passkeys/{id}", p.grace_id);
    let gone = p.ada.send("DELETE", &path, None, None).await;
    assert_eq!((gone.status.as_u16(), gone.body), (200, json!([])));
    assert_eq!(p.ada.send("DELETE", &path, None, None).await.status, 404);

    // One that counts goes only by somebody who showed who they are, or nobody could keep theirs.
    let phone = Phone::new();
    let id = add(&p.grace, &phone).await["id"].as_str().unwrap().to_string();
    p.run("UPDATE platform.staff_passkey SET counts_from = now()").await;
    let (own, path) = (format!("/v1/session/passkeys/{id}"), format!("/v1/staff/{}/passkeys/{id}", p.grace_id));
    assert_eq!(p.grace.send("DELETE", &own, None, None).await.body["type"], "prove_again");
    assert_eq!(p.ada.send("DELETE", &path, None, None).await.body["type"], "prove_again");
    // Nobody else's is reached by asking for one's own.
    assert_eq!(p.ada.send("DELETE", &own, None, None).await.status, 404);
    assert_eq!(p.grace.get("/v1/session/profile").await.body["passkeys"][0]["counts"], json!(true));
    assert_eq!(prove(&p.grace, &phone).await.status, 204);
    assert_eq!(p.grace.send("DELETE", &own, None, None).await.status, 204);
    assert_eq!(p.grace.get("/v1/session/profile").await.body["passkeys"], json!([]));
    // A lost one is replaced the way the first was made.
    p.run("UPDATE platform.staff_session SET proved_at = NULL").await;
    assert_eq!(add(&p.grace, &Phone::new()).await["counts"], json!(false));
}
