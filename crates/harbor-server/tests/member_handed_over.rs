//! Members who come over with their sign-in of the system the club still uses, and everybody who tries to come as them.
#![allow(clippy::unwrap_used)]

mod common;

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::Body;
use axum::http::Request;
use chrono::{DateTime, TimeDelta, Utc};
use common::Browser;
use common::far::{self, KEY};
use common::front::{Front, followed_with, follows};
use common::members::{Device, HOME, Reply, World, text};
use harbor::address::Address;
use harbor::app::behind;
use harbor::developer::sample::Sample;
use harbor::reader::carry::{self, What};
use harbor::reader::outside::Question;
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{Person, System};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const THEIRS: &str = "urn:harbor:token-type:current-system";
const ADDRESS: &str = "https://members.example.com";
const ADAS: &str = "green-lantern-on-the-pier";
const BENS: &str = "red-lantern-on-the-pier";
const CLEOS: &str = "blue-lantern-on-the-pier";

struct Club {
    f: Front,
    w: World,
    staff: Browser,
    connection: Uuid,
    phone: Device,
}

fn system() -> System {
    let mut system = System::default();
    for (id, token) in [("P1", ADAS), ("P2", BENS), ("P3", CLEOS), ("P9", "nobody-knows-this-one")] {
        system.people.insert(id.into(), Person { signed_in: Some(token.into()), ..Person::default() });
    }
    system
}

/// A club whose doors ask the other system. Ada and Cleo are adults, and Ben is Ada's child.
async fn club(pool: PgPool) -> Club {
    let files = [
        ("people", "id,first_name,last_name,birth_date,home_club_id\nP1,Ada,Moss,1980-02-03,C1\nP2,Ben,Moss,2016-05-06,C1\nP3,Cleo,Hart,1985-02-03,C1\n"),
        ("contacts", "id,person_id,kind,value,is_primary\nE1,P1,email,ada@example.com,true\nE3,P3,email,cleo@example.com,true\n"),
    ];
    let f = followed_with(pool, &files).await;
    let saved = f.save(0, &["access", "classes"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    f.faults(system(), &[]).await;
    sqlx::query("UPDATE members.setting SET address = $1").bind(HOME).execute(&f.pool).await.unwrap();
    follows(&f, "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT gen_random_uuid(), a.id, b.id, 'guardian', '{book_for,view}' FROM people.person a, people.person b WHERE a.first_name = 'Ada' AND b.first_name = 'Ben'").await;
    let mut w = World { app: f.app.clone(), key: String::new(), id: Uuid::nil(), old: None };
    (w.id, w.key) = w.site("Tidewater app").await;
    let connection = sqlx::query_scalar("SELECT id FROM platform.app_connection").fetch_one(&f.pool).await.unwrap();
    Club { staff: w.staff().await, f, w, connection, phone: Device::new() }
}

async fn switched_on(pool: PgPool) -> Club {
    let c = club(pool).await;
    let on = c.switch(0, ADDRESS, true).await;
    assert_eq!(on.status, 200, "{}", on.body);
    c
}

impl Club {
    async fn switch(&self, version: i64, address: &str, on: bool) -> common::Reply {
        let path = format!("/v1/member-sign-in/hand-over/{}", self.connection);
        self.staff.send("PUT", &path, Some(version), Some(json!({ "address": address, "on": on }))).await
    }
    /// What the phone does when the app is opened.
    async fn come(&self, phone: &Device, name: &str, token: &str) -> Reply {
        self.ask(phone, &[("subject_name", name), ("subject_token", token)]).await
    }
    async fn ask(&self, phone: &Device, more: &[(&str, &str)]) -> Reply {
        self.room().await;
        let proof = self.w.fresh(phone).await;
        let mut all = vec![("grant_type", EXCHANGE), ("subject_token_type", THEIRS)];
        all.extend_from_slice(more);
        self.w.token(&[("dpop", &proof)], &all).await
    }
    /// The general limits are for other tests. What an address sent that nobody knew stays counted.
    async fn room(&self) {
        self.w.run("DELETE FROM members.rate WHERE bucket NOT LIKE 'hand-over-wrong:%'").await;
    }
    /// The same from one address on the network.
    async fn from(&self, address: &str, name: &str, token: &str) -> Reply {
        self.room().await;
        self.at_once_from(address, name, token).await
    }
    async fn at_once_from(&self, address: &str, name: &str, token: &str) -> Reply {
        let proof = self.w.fresh(&self.phone).await;
        let fields =
            [("client_id", self.w.key.as_str()), ("grant_type", EXCHANGE), ("subject_token_type", THEIRS), ("subject_name", name), ("subject_token", token)];
        let form = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        let r = Request::builder().method("POST").uri("/v1/oauth/token").header("content-type", "application/x-www-form-urlencoded").header("dpop", proof);
        let mut r = r.body(Body::from(form)).unwrap();
        r.extensions_mut().insert(Address::at(address.parse().unwrap()));
        self.answer(r).await
    }
    /// The count of an address begins again at every quarter of an hour, and not in the middle of a test.
    async fn early(&self) {
        let left: f64 = sqlx::query_scalar("SELECT (900 - extract(epoch FROM now())::numeric % 900)::float8").fetch_one(&self.f.pool).await.unwrap();
        if left < 90.0 {
            tokio::time::sleep(std::time::Duration::from_secs_f64(left + 0.1)).await;
        }
    }
    async fn made_up(&self, address: &str, many: usize) {
        for n in 0..many {
            assert_eq!(self.from(address, &format!("X{n}"), "made-up").await.error(), "sign_in_needed");
        }
    }
    async fn paused_until(&self) -> Value {
        self.staff.get("/v1/member-sign-in/hand-over").await.body[0]["paused_until"].clone()
    }
    /// What the app does when its own user signs out.
    async fn signs_out(&self, tokens: &Value) {
        let form = [("client_id", self.w.key.as_str()), ("token", text(tokens, "refresh_token"))];
        let gone = self.w.call("POST", "/v1/oauth/revoke", &[], Some(&form)).await;
        assert_eq!(gone.status, 200, "{}", gone.text);
    }
    async fn ada(&self) -> String {
        let came = self.come(&self.phone, "P1", ADAS).await;
        assert_eq!(came.status, 200, "{}", came.text);
        text(&came.body, "access_token").into()
    }
    async fn call(&self, token: &str, method: &str, path: &str, body: Option<Value>) -> Reply {
        let proof = self.phone.for_token(method, path, token);
        let r = Request::builder().method(method).uri(path).header("authorization", format!("DPoP {token}")).header("dpop", proof);
        let r = match body {
            Some(b) => r.header("content-type", "application/json").body(Body::from(b.to_string())),
            None => r.body(Body::empty()),
        };
        self.answer(r.unwrap()).await
    }
    async fn answer(&self, r: Request<Body>) -> Reply {
        let (parts, body) = behind(self.f.app.clone(), Arc::new(Sample::default())).oneshot(r).await.unwrap().into_parts();
        let text = String::from_utf8_lossy(&body.collect().await.unwrap().to_bytes()).into_owned();
        Reply { status: parts.status.as_u16(), headers: parts.headers, body: serde_json::from_str(&text).unwrap_or(Value::Null), text }
    }
    async fn cards(&self, token: &str) -> Reply {
        self.call(token, "POST", "/v1/me/entry-cards", Some(json!({ "club_id": self.f.club }))).await
    }
    async fn why(&self) -> String {
        sqlx::query_scalar("SELECT after ->> 'reason' FROM platform.audit_log WHERE action IN ('member.hand_over_refused', 'member.sign_in_refused') ORDER BY occurred_at DESC, id DESC LIMIT 1")
            .fetch_one(&self.f.pool)
            .await
            .unwrap()
    }
    async fn ends_in(&self) -> TimeDelta {
        let at: DateTime<Utc> = sqlx::query_scalar("SELECT expires_at FROM members.session WHERE 'handed_over' = ANY (ways) AND ended_at IS NULL")
            .fetch_one(&self.f.pool)
            .await
            .unwrap();
        at - Utc::now()
    }
    /// As if the last time the phone did it was this long ago.
    async fn later(&self, days: i32) {
        sqlx::query("UPDATE members.handed_over SET renewed_at = renewed_at - make_interval(days => $1)").bind(days).execute(&self.f.pool).await.unwrap();
    }
}

fn about(time: TimeDelta, days: i64) -> bool {
    time <= TimeDelta::days(days) && time > TimeDelta::days(days) - TimeDelta::minutes(5)
}

/// What was sent is in no table, whole or as the other system reads it.
async fn is_nowhere(pool: &PgPool, secret: &str) {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', table_schema, table_name) FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema')",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    for table in tables {
        // The invented system keeps its own people there.
        if table == "platform.connected" {
            continue;
        }
        let sql = format!("SELECT count(*) FROM {table} t WHERE t::text LIKE '%{secret}%'");
        let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap();
        assert_eq!(found, 0, "it is in {table}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_member_comes_over_without_typing_anything(pool: PgPool) {
    let c = switched_on(pool).await;
    let came = c.come(&c.phone, "P1", ADAS).await;
    assert_eq!((came.status, text(&came.body, "token_type"), text(&came.body, "scope")), (200, "DPoP", "entry bookings"), "{}", came.text);
    let token = text(&came.body, "access_token");
    let cards = c.cards(token).await;
    let shown = cards.body["cards"].as_array().unwrap();
    assert_eq!((cards.status, shown.len(), &shown[0]["person_id"]), (200, 1, &json!(c.f.ada)), "her own and not her child's: {}", cards.text);
    assert!(shown[0]["code"]["text"].as_str().unwrap().ends_with(".P1"));
    assert!(about(c.ends_in().await, 7));
    for secret in [ADAS, "UDE6Z3JlZW4"] {
        is_nowhere(&c.f.pool, secret).await;
    }
    let line: Value = sqlx::query_scalar("SELECT jsonb_build_object('actor', actor ->> 'kind', 'ways', after -> 'ways', 'person', person_id) FROM platform.audit_log WHERE action = 'member.signed_in'")
        .fetch_one(&c.f.pool)
        .await
        .unwrap();
    assert_eq!(line, json!({ "actor": "app", "ways": ["handed_over"], "person": c.f.ada }));

    // The answer was lost, so the phone asks at once again. After that, once a day.
    let again = c.come(&c.phone, "P1", ADAS).await;
    assert_eq!((again.status, c.cards(token).await.status), (200, 401), "what was in the lost answer stops");
    sqlx::query("UPDATE members.handed_over SET renewed_at = now() - interval '2 hours'").execute(&c.f.pool).await.unwrap();
    assert_eq!(c.come(&c.phone, "P1", ADAS).await.error(), "not_yet");
    c.later(1).await;
    sqlx::query("UPDATE members.session SET expires_at = now() + interval '2 days' WHERE 'handed_over' = ANY (ways)").execute(&c.f.pool).await.unwrap();
    assert_eq!(c.come(&c.phone, "P1", ADAS).await.status, 200);
    assert!(about(c.ends_in().await, 7), "another week");
    // Its own refresh token gives new tokens and no more time.
    sqlx::query("UPDATE members.session SET expires_at = now() + interval '2 days' WHERE 'handed_over' = ANY (ways)").execute(&c.f.pool).await.unwrap();
    let last = {
        c.later(1).await;
        c.come(&c.phone, "P1", ADAS).await.body
    };
    sqlx::query("UPDATE members.session SET expires_at = now() + interval '2 days' WHERE 'handed_over' = ANY (ways)").execute(&c.f.pool).await.unwrap();
    let proof = c.w.fresh(&c.phone).await;
    assert_eq!(c.w.refresh(&[("dpop", &proof)], &last).await.status, 200);
    assert!(about(c.ends_in().await, 2));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_is_not_surely_this_member_stays_out(pool: PgPool) {
    let c = club(pool).await;
    assert_eq!(c.come(&c.phone, "P1", ADAS).await.error(), "invalid_target", "it is off until somebody switches it on");
    assert_eq!(c.switch(0, ADDRESS, true).await.status, 200);

    let no = async |what: &str, name: &str, token: &str, why: &str| {
        let r = c.come(&c.phone, name, token).await;
        assert_eq!((r.status, r.error()), (400, "sign_in_needed"), "{what}: {}", r.text);
        assert_eq!(c.why().await, why, "{what}");
    };
    let unknown = "the other system does not know this sign-in";
    no("a made up sign-in", "P1", "green-lantern", unknown).await;
    no("somebody else's sign-in", "P1", CLEOS, unknown).await;
    no("somebody else's name", "P3", ADAS, unknown).await;
    no("nobody in the import", "P9", "nobody-knows-this-one", "the import has nobody for this sign-in, or more than one").await;
    no("a child", "P2", BENS, "they are kept from signing in, or are a child").await;
    for fault in [Fault::Down, Fault::AnswerLost, Fault::Nonsense, Fault::BadGateway, Fault::Slow(11)] {
        c.f.next(&[fault]).await;
        let why =
            if matches!(fault, Fault::Nonsense | Fault::BadGateway) { "the other system did not answer clearly" } else { "the other system did not answer" };
        no(&format!("{fault:?}"), "P1", ADAS, why).await;
    }
    for bad in [
        vec![("subject_token", ADAS)],
        vec![("subject_name", "P1")],
        vec![("subject_name", "P1:x"), ("subject_token", ADAS)],
        vec![("subject_name", "P1"), ("subject_token", "a b")],
    ] {
        assert_eq!(c.ask(&c.phone, &bad).await.error(), "invalid_request", "{bad:?}");
    }
    let more = [("subject_name", "P1"), ("subject_token", ADAS), ("scope", "entry profile")];
    assert_eq!(c.ask(&c.phone, &more).await.error(), "invalid_scope");
    let bare = c.w.token(&[], &[("grant_type", EXCHANGE), ("subject_token_type", THEIRS), ("subject_name", "P1"), ("subject_token", ADAS)]).await;
    assert_eq!(bare.error(), "invalid_dpop_proof", "a phone without a key");

    // Each of these is put back before the next.
    for (what, sql, back, why) in [
        (
            "a closed record",
            "UPDATE people.person SET status = 'closed' WHERE first_name = 'Ada'",
            "UPDATE people.person SET status = 'active' WHERE first_name = 'Ada'",
            "they are kept from signing in, or are a child",
        ),
        (
            "two records from there",
            "INSERT INTO platform.import_record (source, file, source_key, fingerprint, target_id, target_version, batch_id) SELECT source, file, 'P1b', fingerprint, target_id, target_version, batch_id FROM platform.import_record WHERE file = 'people' AND source_key = 'P1'",
            "DELETE FROM platform.import_record WHERE source_key = 'P1b'",
            "the import has nobody for this sign-in, or more than one",
        ),
        (
            "no club of theirs",
            "UPDATE people.person SET home_club_id = NULL WHERE first_name = 'Ada'",
            "UPDATE people.person SET home_club_id = (SELECT club_id FROM platform.connected) WHERE first_name = 'Ada'",
            "the other system does not decide about them",
        ),
        (
            "Harbor decides",
            "SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'here' WHERE area = 'access'",
            "SELECT platform.changing_hands(); UPDATE platform.run_by SET runner = 'there' WHERE area = 'access'",
            "the other system does not decide about them",
        ),
        (
            "nothing connected",
            "UPDATE platform.connected SET areas = '{classes}'",
            "UPDATE platform.connected SET areas = '{access,classes}'",
            "no club uses the other system for entry any more",
        ),
    ] {
        follows(&c.f, sql).await;
        no(what, "P1", ADAS, why).await;
        follows(&c.f, back).await;
    }
    sqlx::query("INSERT INTO people.block (id, person_id, club_id, scope, reason, starts_on, made_by) SELECT gen_random_uuid(), $1, $2, '{sign_in}', 'x', platform.today(NULL) - 1, '{}'")
        .bind(c.f.ada)
        .bind(c.f.club)
        .execute(&c.f.pool)
        .await
        .unwrap();
    no("a blocked member", "P1", ADAS, "they are kept from signing in, or are a child").await;
    c.w.run("UPDATE people.block SET lifted_at = now(), lifted_by = '{}'").await;
    let count = c.w.count("SELECT count(*) FROM members.session").await;
    assert_eq!((count, c.come(&c.phone, "P1", ADAS).await.status), (0, 200), "and nothing of this was left behind");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn it_is_good_for_coming_in_and_bookings_and_for_no_other_route(pool: PgPool) {
    let c = switched_on(pool).await;
    let token = c.ada().await;
    let good: BTreeSet<&str> = [
        "post /v1/me/entry-cards",
        "get /v1/me/clubs",
        "get /v1/me/clubs/{id}/today",
        "get /v1/me/classes",
        "get /v1/me/classes/{id}/cover",
        "get /v1/me/usual-classes",
        "get /v1/me/bookings",
        "post /v1/me/bookings",
        "delete /v1/me/bookings/{id}",
        "get /v1/me/requests",
        "get /v1/me/requests/{id}",
    ]
    .into();
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let (mut taken, mut refused) = (BTreeSet::new(), 0);
    for (path, methods) in spec["paths"].as_object().unwrap() {
        if path.starts_with("/v1/oauth/") {
            continue;
        }
        let filled = path.split('/').map(|p| if p.starts_with('{') { Uuid::nil().to_string() } else { p.into() }).collect::<Vec<_>>().join("/");
        for (method, about) in methods.as_object().unwrap().iter().filter(|m| ["get", "post", "put", "patch", "delete"].contains(&m.0.as_str())) {
            // Open to anybody, so a sign-in changes nothing there.
            if about["security"] == json!([]) {
                continue;
            }
            c.w.run("DELETE FROM members.rate").await;
            let r = c.call(&token, &method.to_uppercase(), &filled, (method != "get").then(|| json!({}))).await;
            let name = format!("{method} {path}");
            if path == "/v1/me" || path.starts_with("/v1/me/") {
                if good.contains(name.as_str()) {
                    assert!(r.status != 401 && r.error() != "sign_in_needed", "{name}: {}", r.text);
                    taken.insert(name);
                    continue;
                }
                assert_eq!((r.status, r.error()), (403, "sign_in_needed"), "{name}: {}", r.text);
            } else {
                assert!(r.status == 401, "{name}: {} {}", r.status, r.text);
            }
            refused += 1;
        }
    }
    assert_eq!(taken.iter().map(String::as_str).collect::<BTreeSet<_>>(), good);
    assert!(refused > 500, "{refused}");

    // Ben is her child, and that is for a sign-in she made herself.
    let ben: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ben'").fetch_one(&c.f.pool).await.unwrap();
    let for_ben = c.call(&token, "POST", "/v1/me/bookings", Some(json!({ "class_id": Uuid::nil(), "person_id": ben }))).await;
    assert_eq!((for_ben.status, for_ben.body["detail"].as_str().unwrap_or_default().contains("person")), (404, true), "{}", for_ben.text);
    assert_eq!(c.call(&token, "GET", &format!("/v1/me/bookings?person_id={ben}"), None).await.status, 404);
    // Without its key it is nothing.
    assert_eq!(c.w.me("Bearer", &json!({ "access_token": token }), None).await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_phone_goes_by_email_and_the_first_one_goes_out(pool: PgPool) {
    let c = switched_on(pool).await;
    let first = c.ada().await;
    let other = Device::new();
    let no = c.come(&other, "P1", ADAS).await;
    assert_eq!((no.error(), c.why().await.as_str()), ("sign_in_needed", "they are signed in on another phone"), "{}", no.text);
    assert_eq!(c.cards(&first).await.status, 200, "trying ends nothing");

    let page = c.w.open(&[]).await;
    page.post("/v1/oauth/email", &[("email", "ada@example.com"), ("by", "code")]).await;
    let code = page.mailed().await.unwrap();
    let mail = String::from_utf8(c.f.app.files.get(&format!("mail/{}.txt", page.attempt)).await.unwrap().unwrap()).unwrap();
    let day: chrono::NaiveDate = sqlx::query_scalar("SELECT (now() AT TIME ZONE time_zone)::date FROM platform.club").fetch_one(&c.f.pool).await.unwrap();
    let day = day.format("since %B %-d, %Y.").to_string();
    assert!(mail.contains(&day) && mail.contains("that phone is signed out"), "{mail}");
    assert_eq!(c.cards(&first).await.status, 200, "asking for a code ends nothing");
    page.post("/v1/oauth/code", &[("code", &code)]).await;
    page.post("/v1/oauth/go-on", &[]).await;
    assert_eq!(c.cards(&first).await.status, 401, "the first phone is out at once");

    // It does not come back by itself, and neither does another.
    c.later(2).await;
    for phone in [&c.phone, &other] {
        assert_eq!(c.come(phone, "P1", ADAS).await.error(), "sign_in_needed");
    }
    // Nobody is told of a phone that is not there.
    let page = c.w.open(&[]).await;
    page.post("/v1/oauth/email", &[("email", "ada@example.com"), ("by", "code")]).await;
    page.mailed().await.unwrap();
    let mail = String::from_utf8(c.f.app.files.get(&format!("mail/{}.txt", page.attempt)).await.unwrap().unwrap()).unwrap();
    assert!(!mail.contains("that phone"), "{mail}");

    // Somebody who signed in by email has their phone, so nothing comes over for them.
    c.w.sign_in("cleo@example.com", None).await;
    assert_eq!((c.come(&other, "P3", CLEOS).await.error(), c.why().await.as_str()), ("sign_in_needed", "they are signed in on another phone"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_email_does_not_take_the_place_of_a_phone(pool: PgPool) {
    let c = switched_on(pool).await;
    let first = c.ada().await;
    let tries = async |email: &str| {
        let page = c.w.open(&[]).await;
        let said = page.by_code(email).await;
        if said.text.contains("data-passkey=\"new\"") { page.post("/v1/oauth/go-on", &[]).await } else { said }
    };
    // Somebody had the club write down another email, in Harbor or in the other system.
    follows(&c.f, "INSERT INTO people.person_contact (id, person_id, kind, value) VALUES (gen_random_uuid(), '{ada}', 'email', 'new@example.com')").await;
    for email in ["new@example.com", "ada@example.com"] {
        let no = tries(email).await;
        assert!(no.status == 403 && no.text.contains("front desk"), "{email}: {} {}", no.status, no.text);
    }
    assert_eq!((c.cards(&first).await.status, c.why().await.as_str()), (200, "a phone is signed in as them, and this email is newer"));
    // Months later the new one is still newer than the phone, and the old one is good again.
    c.w.run("UPDATE members.email_change SET made_at = now() - interval '31 days'").await;
    c.w.run("UPDATE members.handed_over SET made_at = now() - interval '40 days'").await;
    follows(&c.f, "UPDATE people.person_contact SET created_at = now() - interval '50 days' WHERE value = 'ada@example.com'").await;
    assert_eq!(tries("new@example.com").await.status, 403);
    assert_eq!(c.cards(&first).await.status, 200);
    assert_eq!(tries("ada@example.com").await.status, 303);
    assert_eq!(c.cards(&first).await.status, 401);
}

/// Somebody types an email and the code from it. A browser that could make a passkey is asked about one first.
async fn by_email(c: &Club, email: &str) -> Reply {
    c.w.run("DELETE FROM members.rate").await;
    let page = c.w.open(&[]).await;
    let said = page.by_code(email).await;
    if said.text.contains("data-passkey=\"new\"") { page.post("/v1/oauth/go-on", &[]).await } else { said }
}

const NEW_EMAIL: &str = "INSERT INTO people.person_contact (id, person_id, kind, value) VALUES (gen_random_uuid(), '{ada}', 'email', 'new@example.com')";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_sign_in_that_ran_out_turns_no_email_away(pool: PgPool) {
    let c = switched_on(pool).await;
    c.ada().await;
    follows(&c.f, NEW_EMAIL).await;
    for over in ["expires_at", "idle_until"] {
        sqlx::query(
            "UPDATE members.session SET ended_at = NULL, ended_why = NULL, expires_at = now() + interval '1 day', idle_until = now() + interval '1 day'
             WHERE id = (SELECT session_id FROM members.handed_over)",
        )
        .execute(&c.f.pool)
        .await
        .unwrap();
        assert_eq!(by_email(&c, "new@example.com").await.status, 403, "{over}");
        // Whatever turns somebody away is seen at the desk, and can be ended there.
        let at_desk = c.staff.get(&format!("/v1/people/{}/sign-ins", c.f.ada)).await.body;
        assert!(at_desk.as_array().unwrap().iter().any(|s| s["app"] == "Tidewater app"), "{at_desk}");
        let sql = format!("UPDATE members.session SET {over} = now() - interval '1 minute' WHERE id = (SELECT session_id FROM members.handed_over)");
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&c.f.pool).await.unwrap();
        let said = by_email(&c, "new@example.com").await;
        assert_eq!(said.status, 303, "{over}: {}", said.text);
        assert_eq!(c.w.count("SELECT count(*) FROM members.session WHERE 'handed_over' = ANY (ways) AND ended_at IS NULL").await, 0, "{over}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_phone_comes_over_when_the_first_one_ran_out(pool: PgPool) {
    let c = switched_on(pool).await;
    let first = c.ada().await;
    follows(&c.f, NEW_EMAIL).await;
    c.w.run("UPDATE members.session SET expires_at = now() - interval '1 minute' WHERE 'handed_over' = ANY (ways)").await;
    let came = c.come(&Device::new(), "P1", ADAS).await;
    assert_eq!(came.status, 200, "{}", came.text);
    assert_eq!((c.come(&c.phone, "P1", ADAS).await.error(), c.cards(&first).await.status), ("sign_in_needed", 401));
    assert_eq!(by_email(&c, "new@example.com").await.status, 403, "a newer email does not become an older one by that");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn switched_on_again_they_come_over_anew_and_whoever_was_signed_out_does_not(pool: PgPool) {
    let c = switched_on(pool).await;
    let mut version = 1;
    let mut switch = async |on: bool| {
        let done = c.switch(version, ADDRESS, on).await;
        assert_eq!(done.status, 200, "{}", done.body);
        version += 1;
    };
    let first = c.ada().await;
    switch(false).await;
    assert_eq!(c.cards(&first).await.status, 401);
    switch(true).await;
    assert_eq!(c.cards(&first).await.status, 401, "nothing from before is good again");
    assert_eq!(c.come(&c.phone, "P1", CLEOS).await.error(), "sign_in_needed", "the other system is asked again");
    c.f.next(&[Fault::Down]).await;
    assert_eq!(c.come(&c.phone, "P1", ADAS).await.error(), "sign_in_needed");
    let second = c.ada().await;
    assert_eq!(c.cards(&second).await.status, 200);
    assert!(about(c.ends_in().await, 7));

    // The desk signs her out everywhere, and the switch does not bring her back.
    let out = async || {
        let out = c.staff.send("DELETE", &format!("/v1/people/{}/sign-ins", c.f.ada), None, None).await;
        assert_eq!(out.status, 204, "{}", out.body);
    };
    out().await;
    switch(false).await;
    switch(true).await;
    assert_eq!((c.come(&c.phone, "P1", ADAS).await.error(), c.why().await.as_str()), ("sign_in_needed", "the sign-in that came over was ended"));

    // The same when it was the desk while it was off. Whoever signed out in the app comes over again, with that phone alone.
    let cleos = Device::new();
    for herself in [false, true] {
        c.w.run("DELETE FROM members.handed_over").await;
        let came = c.come(&cleos, "P3", CLEOS).await;
        assert_eq!(came.status, 200, "{}", came.text);
        switch(false).await;
        if herself {
            c.signs_out(&came.body).await;
        } else {
            let cleo: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Cleo'").fetch_one(&c.f.pool).await.unwrap();
            assert_eq!(c.staff.send("DELETE", &format!("/v1/people/{cleo}/sign-ins"), None, None).await.status, 204);
        }
        switch(true).await;
        assert_eq!(c.come(&Device::new(), "P3", CLEOS).await.error(), "sign_in_needed", "herself: {herself}");
        assert_eq!(c.come(&cleos, "P3", CLEOS).await.status, if herself { 200 } else { 400 }, "herself: {herself}");
    }
}

/// What the client's tests take for granted about Harbor, with the same members on one phone.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_signed_out_in_the_app_comes_over_again_with_that_phone(pool: PgPool) {
    let c = switched_on(pool).await;
    let phone = &c.phone;
    let first = c.come(phone, "P1", ADAS).await;
    c.signs_out(&first.body).await;
    let cleo = c.come(phone, "P3", CLEOS).await;
    assert_eq!((first.status, cleo.status), (200, 200), "{}", cleo.text);
    c.signs_out(&cleo.body).await;
    // Both questions are asked again, so a name alone is not enough.
    assert_eq!(c.come(phone, "P1", CLEOS).await.error(), "sign_in_needed");
    let other = Device::new();
    assert_eq!((c.come(&other, "P1", ADAS).await.error(), c.why().await.as_str()), ("sign_in_needed", "the sign-in that came over was ended"));
    let again = c.come(phone, "P1", ADAS).await;
    assert_eq!(again.status, 200, "{}", again.text);
    assert_eq!(c.cards(text(&again.body, "access_token")).await.status, 200);
    assert_eq!(c.cards(text(&first.body, "access_token")).await.status, 401, "nothing from before is good again");
    assert!(about(c.ends_in().await, 7));
    assert_eq!(
        c.w.count("SELECT count(*) FROM members.session WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Ada') AND ended_at IS NULL").await,
        1
    );

    // Another app of the club is another place to sign out from.
    c.signs_out(&again.body).await;
    let mut there = World { app: c.f.app.clone(), key: String::new(), id: Uuid::nil(), old: None };
    (there.id, there.key) = there.site("Another app").await;
    c.room().await;
    let proof = there.fresh(phone).await;
    let fields = [("grant_type", EXCHANGE), ("subject_token_type", THEIRS), ("subject_name", "P1"), ("subject_token", ADAS)];
    assert_eq!(there.token(&[("dpop", &proof)], &fields).await.error(), "sign_in_needed");

    // Signed out as she is, the desk closes it, and then that phone stays out too.
    let out = c.staff.send("DELETE", &format!("/v1/people/{}/sign-ins", c.f.ada), None, None).await;
    assert_eq!(out.status, 204, "{}", out.body);
    assert_eq!(c.come(phone, "P1", ADAS).await.error(), "sign_in_needed");

    // So it does once she signed in by email. Whoever had the phone before her is not let in when she is gone again.
    let second = c.come(phone, "P3", CLEOS).await;
    c.signs_out(&second.body).await;
    let own = c.w.sign_in("cleo@example.com", None).await;
    assert_eq!(c.come(phone, "P3", CLEOS).await.error(), "sign_in_needed");
    c.signs_out(&own).await;
    assert_eq!((c.come(phone, "P3", CLEOS).await.error(), c.why().await.as_str()), ("sign_in_needed", "the sign-in that came over was ended"));

    // A token that was used twice is no signing out.
    c.w.run("DELETE FROM members.handed_over").await;
    let tokens = c.come(phone, "P3", CLEOS).await.body;
    let proof = || c.w.fresh(phone);
    let next = c.w.refresh(&[("dpop", &proof().await)], &tokens).await.body;
    assert_eq!(c.w.refresh(&[("dpop", &proof().await)], &next).await.status, 200);
    assert_eq!(c.w.refresh(&[("dpop", &proof().await)], &tokens).await.status, 400);
    c.signs_out(&next).await;
    assert_eq!(c.come(phone, "P3", CLEOS).await.error(), "sign_in_needed");
}

/// On her own page a member ends the app, after her phone signed out of it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_app_the_member_ended_lets_no_phone_come_over_again(pool: PgPool) {
    const MINE: &str = "/v1/oauth/my-sign-in";
    let c = switched_on(pool).await;
    c.w.run(
        "INSERT INTO members.consent (person_id, app_id, scopes) SELECT p.id, a.id, '{entry}' FROM people.person p, members.app a WHERE p.first_name = 'Ada'",
    )
    .await;
    c.room().await;
    let page = c.w.page(MINE).await;
    let mut came = page.by_code("ada@example.com").await;
    if came.status == 200 {
        came = page.post("/v1/oauth/go-on", &[]).await;
    }
    assert_eq!(came.status, 303, "{}", came.text);
    let cookie = came.headers["set-cookie"].to_str().unwrap().split(';').next().unwrap();

    for _ in 0..2 {
        let tokens = c.come(&c.phone, "P1", ADAS).await;
        assert_eq!(tokens.status, 200, "signing out alone closes nothing: {}", tokens.text);
        c.signs_out(&tokens.body).await;
    }
    let headers = [("cookie", cookie), ("origin", HOME), ("sec-fetch-site", "same-origin")];
    let app = c.w.id.to_string();
    let what: [(&str, &str); 2] = [("act", "app_end"), ("id", &app)];
    let ended = c.w.call("POST", MINE, &headers, Some(&what)).await;
    assert!(ended.status == 200 && ended.text.contains("That app can no longer see anything."), "{} {}", ended.status, ended.text);
    assert_eq!((c.come(&c.phone, "P1", ADAS).await.error(), c.why().await.as_str()), ("sign_in_needed", "the sign-in that came over was ended"));
}

const COUNTED: &str = "SELECT refused::bigint FROM platform.hand_over";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_address_that_sends_made_up_names_waits_alone(pool: PgPool) {
    let c = switched_on(pool).await;
    c.early().await;
    let (theirs, ours) = ("203.0.113.9", "198.51.100.4");
    // One that is known in between begins the count again.
    c.made_up(theirs, 9).await;
    assert_eq!(c.from(theirs, "P3", CLEOS).await.status, 200);
    c.made_up(theirs, 9).await;
    assert_eq!(c.why().await, "the other system does not know this sign-in");
    c.made_up(theirs, 1).await;
    assert_eq!(c.why().await, "the other system did not know 10 sign-ins in a row from one address, which has to wait now");
    assert_eq!(c.from(theirs, "P1", ADAS).await.error(), "sign_in_needed", "nobody is asked about from there");
    assert_eq!((c.from(ours, "P1", ADAS).await.status, c.paused_until().await), (200, Value::Null), "everybody else comes over");

    // Many at the same moment count no further than that.
    let all = futures_util::future::join_all((0..30).map(|n| {
        let (c, name) = (&c, format!("Y{n}"));
        async move { c.at_once_from("203.0.113.10", &name, "made-up").await.status }
    }))
    .await;
    assert!(all.iter().all(|s| *s == 400), "{all:?}");
    assert_eq!(c.w.count(COUNTED).await, 10);
    // Nor does one that begins again each time it may, for hours.
    for _ in 0..12 {
        c.w.run("DELETE FROM members.rate").await;
        c.w.run("UPDATE platform.hand_over SET refused_since = refused_since - interval '15 minutes'").await;
        c.made_up(theirs, 11).await;
        assert_eq!(c.paused_until().await, Value::Null);
    }
    assert!(c.w.count(COUNTED).await <= 10);

    // A home has very many addresses of the newer kind, and all of them are one.
    c.made_up("2001:db8:1:2::1", 5).await;
    c.made_up("2001:db8:1:2:ffff::7", 5).await;
    c.later(2).await;
    assert_eq!(c.from("2001:db8:1:2:8::8", "P1", ADAS).await.error(), "sign_in_needed");
    assert_eq!(c.from("2001:db8:1:3::1", "P1", ADAS).await.status, 200);
    let kept = c.w.count("SELECT count(*) FROM members.rate WHERE bucket LIKE '%203.0%' OR bucket LIKE '%2001:%'").await;
    assert_eq!(kept, 0, "no address is written down");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_answer_says_nothing_about_a_sign_in(pool: PgPool) {
    let c = switched_on(pool).await;
    c.early().await;
    let here = "203.0.113.9";
    c.made_up(here, 9).await;
    for fault in [Fault::Down, Fault::AnswerLost, Fault::Nonsense, Fault::BadGateway].into_iter().cycle().take(12) {
        c.f.next(&[fault]).await;
        assert_eq!(c.from(here, "P1", ADAS).await.error(), "sign_in_needed");
    }
    assert_eq!(c.w.count(COUNTED).await, 9);
    assert_eq!(c.from(here, "P1", ADAS).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn very_many_refusals_from_several_addresses_stop_it_for_a_while_and_no_door(pool: PgPool) {
    let c = switched_on(pool).await;
    c.early().await;
    for n in 0..9 {
        c.made_up(&format!("203.0.113.{n}"), 10).await;
    }
    c.ada().await;
    assert_eq!(c.w.count(COUNTED).await, 0, "somebody came over in between");
    for n in 20..29 {
        c.made_up(&format!("203.0.113.{n}"), 10).await;
    }
    c.made_up("203.0.113.40", 9).await;
    assert_eq!(c.paused_until().await, Value::Null);
    c.made_up("203.0.113.41", 1).await;
    assert!(c.paused_until().await.is_string(), "an administrator sees until when");
    c.later(2).await;
    assert_eq!(c.come(&c.phone, "P1", ADAS).await.error(), "sign_in_needed", "nobody is asked about now");
    let quiet: (i32, bool) = sqlx::query_as("SELECT missed, quiet_until IS NULL FROM platform.connected").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(quiet, (0, true), "the doors go on asking");
    let lines =
        c.w.count("SELECT count(*) FROM platform.audit_log WHERE action = 'hand_over.paused' AND actor ->> 'kind' = 'harbor' AND after ->> 'refused' = '100'")
            .await;
    assert_eq!(lines, 1);
    c.w.run("UPDATE platform.hand_over SET paused_until = now()").await;
    assert_eq!((c.come(&c.phone, "P1", ADAS).await.status, c.paused_until().await), (200, Value::Null));
}

/// The release before this one asks for these kinds, and would give a sign-in of its own everything the app may do.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn its_tokens_are_of_a_kind_that_no_older_release_takes(pool: PgPool) {
    let c = switched_on(pool).await;
    let came = c.come(&c.phone, "P1", ADAS).await;
    let old = async || c.w.count("SELECT count(*) FROM members.token WHERE kind IN ('access', 'refresh')").await;
    assert_eq!((old().await, c.w.count("SELECT count(*) FROM members.token").await), (0, 2));
    assert_eq!(c.cards(text(&came.body, "access_token")).await.status, 200);
    let proof = c.w.fresh(&c.phone).await;
    let next = c.w.refresh(&[("dpop", &proof)], &came.body).await;
    assert_eq!((next.status, old().await), (200, 0), "{}", next.text);
    assert_eq!(c.cards(text(&came.body, "access_token")).await.status, 401, "only ever one");
    assert_eq!(c.cards(text(&next.body, "access_token")).await.status, 200);
    // Nor is one of them good as the other.
    assert_eq!(c.cards(text(&next.body, "refresh_token")).await.status, 401);
    for kind in ["access", "refresh"] {
        sqlx::query("UPDATE members.token SET kind = $1 WHERE used_at IS NULL").bind(kind).execute(&c.f.pool).await.unwrap();
        assert_eq!(c.cards(text(&next.body, "access_token")).await.status, 401, "{kind}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_database_holds_the_end(pool: PgPool) {
    let c = switched_on(pool).await;
    c.ada().await;
    for sql in [
        "UPDATE members.session SET ways = '{handed_over,email}'",
        "UPDATE members.session SET scopes = '{entry,billing}'",
        "UPDATE members.session SET key_print = NULL, key_point = NULL",
        "UPDATE members.session SET key_print = 'x'",
        "INSERT INTO members.session (id, app_id, person_id, email, scopes, code_hash, code_expires_at, redirect, challenge, key_print, ways, expires_at) SELECT gen_random_uuid(), app_id, person_id, '', scopes, 'x', now(), '', '', key_print, ways, now() FROM members.session",
    ] {
        assert!(sqlx::query(sql).execute(&c.f.pool).await.is_err(), "{sql}");
    }
    sqlx::query("UPDATE members.session SET expires_at = now() + interval '10 years'").execute(&c.f.pool).await.unwrap();
    assert!(about(c.ends_in().await, 7));

    let turn = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.move_turn (id, move_id, what, name, started_by) SELECT $1, id, 'club', 'x', '{}' FROM platform.move")
        .bind(turn)
        .execute(&c.f.pool)
        .await
        .unwrap();
    let state = async |state: &str| {
        sqlx::query("UPDATE platform.move_turn SET state = $1, switched_at = coalesce(switched_at, now()), snapshot_key = 'x' WHERE id = $2")
            .bind(state)
            .bind(turn)
            .execute(&c.f.pool)
            .await
            .unwrap();
    };
    state("switched").await;
    assert!(about(c.ends_in().await, 30), "from the switch");
    sqlx::query("UPDATE platform.move_turn SET switched_at = now() - interval '20 days'").execute(&c.f.pool).await.unwrap();
    c.w.run("UPDATE members.session SET expires_at = 'infinity'").await;
    assert!(about(c.ends_in().await, 10), "counted from the switch, whatever is asked for later");
    state("returning").await;
    assert!(about(c.ends_in().await, 7), "the other system decides again");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_administrator_switches_it_on_and_off(pool: PgPool) {
    let c = club(pool).await;
    let list = || async { c.staff.get("/v1/member-sign-in/hand-over").await.body[0].clone() };
    let at_first = list().await;
    assert_eq!((&at_first["system"], &at_first["on_since"], &at_first["version"]), (&json!("Harbour Cloud"), &Value::Null, &json!(0)), "{at_first}");
    for bad in [
        "http://members.example.com",
        "https://members.example.com/x",
        "https://members.example.com:8443",
        "https://a@members.example.com",
        "https://127.0.0.1",
        "https://localhost",
        "https://[::1]",
        "members.example.com",
        "",
    ] {
        assert_eq!(c.switch(0, bad, true).await.status, 422, "{bad}");
    }
    // A real name all the same, and not one where this system asks its members.
    for other in ["https://members.example.org", "https://members.example.com.example.net", "https://example.com"] {
        let no = c.switch(0, other, true).await;
        assert!(no.status == 422 && no.body["detail"].as_str().unwrap().contains(ADDRESS), "{other}: {} {}", no.status, no.body);
    }
    let manager = Browser::staff(&c.f.app, "max@example.com", &[("Club manager", None)]).await;
    let path = format!("/v1/member-sign-in/hand-over/{}", c.connection);
    let body = || Some(json!({ "address": ADDRESS, "on": true }));
    assert_eq!(manager.send("PUT", &path, Some(0), body()).await.status, 403);
    // Nor may somebody who may change every other setting.
    c.w.run("INSERT INTO platform.role (name, permissions) VALUES ('Settings', '{settings.manage}')").await;
    let settings = Browser::staff(&c.f.app, "sam@example.com", &[("Settings", None)]).await;
    for on in [true, false] {
        let no = settings.send("PUT", &path, Some(0), Some(json!({ "address": ADDRESS, "on": on }))).await;
        assert_eq!((no.status.as_u16(), no.body["type"].as_str()), (403, Some("forbidden")), "{}", no.body);
    }
    c.w.run("UPDATE platform.staff_session SET proved_at = now() - interval '1 day'").await;
    let old = c.switch(0, ADDRESS, true).await;
    assert_eq!((old.status.as_u16(), old.body["type"].as_str()), (403, Some("prove_again")), "{}", old.body);
    c.w.run("UPDATE platform.staff_session SET proved_at = now()").await;
    assert_eq!(c.switch(3, ADDRESS, true).await.status, 412);
    assert_eq!(c.switch(0, ADDRESS, true).await.status, 200);

    let token = c.ada().await;
    assert_eq!(list().await["signed_in"], 1);
    assert_eq!(c.switch(1, ADDRESS, false).await.status, 200);
    assert_eq!((c.cards(&token).await.status, c.come(&c.phone, "P1", ADAS).await.error()), (401, "invalid_target"));
    let lines: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT action, after ->> 'address', actor ->> 'kind' = 'staff' FROM platform.audit_log WHERE action LIKE 'hand_over.%' ORDER BY occurred_at, id",
    )
    .fetch_all(&c.f.pool)
    .await
    .unwrap();
    assert_eq!(lines, [("hand_over.switched_on".into(), ADDRESS.into(), true), ("hand_over.switched_off".into(), ADDRESS.into(), true)]);
    // No club asks the other system at its doors, so there is nobody to ask.
    c.w.run("UPDATE platform.connected SET areas = '{classes}'").await;
    assert_eq!(c.switch(2, ADDRESS, true).await.status, 409);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn over_a_real_line_it_is_shown_to_one_address_only(pool: PgPool) {
    let mut c = club(pool).await;
    let far = far::stand(system()).await;
    sqlx::query("UPDATE platform.app_connection SET connector = $1, settings = $2")
        .bind(far::CODE)
        .bind(json!(far::settings()))
        .execute(&c.f.pool)
        .await
        .unwrap();
    let keys = tempfile::tempdir().unwrap().keep();
    far::keep_key(&keys, c.connection, far::CODE);
    c.f.app.reader = Some(Arc::new(far.carrier(&keys)));
    c.w.app = c.f.app.clone();
    c.f.app.read(Uuid::now_v7(), Question::Ready).await.unwrap();
    let address = format!("https://{}", far::members_host(far::CODE));
    assert_eq!(c.switch(0, &address, true).await.status, 200);

    assert_eq!(c.come(&c.phone, "P1", CLEOS).await.error(), "sign_in_needed");
    let came = c.come(&c.phone, "P1", ADAS).await;
    assert_eq!(came.status, 200, "{}", came.text);
    let heard = far.heard();
    let (members, harbors): (Vec<_>, Vec<_>) = heard.iter().partition(|t| t.contains("host: members."));
    assert!(members.len() == 2 && !harbors.is_empty());
    assert!(members.iter().all(|t| t.starts_with("GET /my/code ") && t.contains("authorization: Basic ") && !t.contains(KEY)), "{members:?}");
    assert!(harbors.iter().all(|t| t.contains(KEY) && !t.contains("Basic ") && !t.contains(ADAS)));

    // Whatever stands in the database, a sign-in goes to an address of this system.
    c.later(2).await;
    let elsewhere = format!("https://{}", far::members_host(far::NAMED));
    sqlx::query("UPDATE platform.hand_over SET address = $1").bind(&elsewhere).execute(&c.f.pool).await.unwrap();
    assert_eq!(c.come(&c.phone, "P1", ADAS).await.error(), "sign_in_needed");
    assert_eq!(far.heard().len(), heard.len());
    sqlx::query("UPDATE platform.hand_over SET address = $1").bind(&address).execute(&c.f.pool).await.unwrap();

    // Where another function calls out, what waits for it is sealed, and for this address alone.
    c.f.app.reader = None;
    c.w.app = c.f.app.clone();
    c.later(2).await;
    let files = c.f.app.files.clone();
    let carried = async {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            let waiting = files.list("reading/to-deliver").await.unwrap().into_iter().find(|k| !k.contains("/."));
            let Some(key) = waiting else { continue };
            let file = files.get(&key).await.unwrap().unwrap();
            let said = String::from_utf8(file.clone()).unwrap();
            let left: Value = serde_json::from_str(&said).unwrap();
            let names: Vec<&String> = left["what"]["sign_in"].as_object().unwrap().keys().collect();
            // The address is the club's own setting. The name and the sign-in are in what is sealed.
            assert!(names == ["address", "sealed"] && !said.contains(ADAS) && !said.contains("\"P1\""), "{said}");
            let mut moved: carry::Errand = serde_json::from_slice(&file).unwrap();
            let What::SignIn(it) = &mut moved.what else { unreachable!() };
            it.address = format!("https://{}", far::members_host(far::NAMED));
            let before = far.heard().len();
            let brought = format!("{:?}", far.carrier(&keys).carry(&moved).await);
            assert!(brought.contains("NotReached") && far.heard().len() == before, "another address opens nothing: {brought}");
            far.carrier(&keys).carry_file(&files, &key).await.unwrap();
            break;
        }
    };
    let (came, ()) = tokio::join!(c.come(&c.phone, "P1", ADAS), carried);
    assert_eq!(came.status, 200, "{}", came.text);
    for folder in ["reading/to-deliver", "reading/replies"] {
        assert!(files.list(folder).await.unwrap().is_empty(), "nothing is left in {folder}");
    }
}
