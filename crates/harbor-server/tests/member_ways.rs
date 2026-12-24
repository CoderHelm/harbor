//! Attacks on each way a member can sign in: passkeys, passwords, providers, a club's own sign-in, and the
//! page where these are changed.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as B64;
use common::members::{BACK, Device, HOME, Page, Reply, World, text};
use common::provider::{CLIENT, Provider, SECRET};
use harbor::developer::parts::Later;
use harbor::developer::passwords::OldSystem;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

const ADA: &str = "ada@example.com";
const GOOD: &str = "lantern orbit gravel tulip";
const MINE: &str = "/v1/oauth/my-sign-in";

/// What a phone does with passkeys, and what a bad one could do.
struct Phone {
    pair: EcdsaKeyPair,
    id: [u8; 32],
    user: Mutex<String>,
    count: AtomicUsize,
}

impl Phone {
    fn new() -> Self {
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &SystemRandom::new()).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref()).unwrap();
        Phone { pair, id: rand::random(), user: Mutex::default(), count: AtomicUsize::new(1) }
    }
    fn client(kind: &str, challenge: &Value, origin: &str) -> String {
        json!({ "type": kind, "challenge": challenge, "origin": origin, "crossOrigin": false }).to_string()
    }
    fn head(&self, rp: &str, flags: u8) -> Vec<u8> {
        let count = self.count.fetch_add(1, Ordering::SeqCst) as u32;
        [&Sha256::digest(rp)[..], &[flags], &count.to_be_bytes()].concat()
    }
    /// A new passkey, on a page at this origin and for this host.
    fn create(&self, ask: &Value, origin: &str, rp: &str, flags: u8) -> String {
        *self.user.lock().unwrap() = ask["user"]["id"].as_str().unwrap().into();
        let point = self.pair.public_key().as_ref();
        let key = [&[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32][..], &point[1..33], &[0x22, 0x58, 32], &point[33..65]].concat();
        let data = [&self.head(rp, flags | 0x40)[..], &[0; 16], &[0, 32], &self.id, &key].concat();
        let made = [&b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58"[..], &[data.len() as u8], &data].concat();
        let response = json!({ "clientDataJSON": B64.encode(Self::client("webauthn.create", &ask["challenge"], origin)), "attestationObject": B64.encode(made), "transports": ["internal"] });
        self.sent(response)
    }
    fn get(&self, ask: &Value, origin: &str, rp: &str, flags: u8) -> String {
        let client = Self::client("webauthn.get", &ask["challenge"], origin);
        let data = self.head(rp, flags);
        let mark = self.pair.sign(&SystemRandom::new(), &[&data[..], &Sha256::digest(&client)].concat()).unwrap();
        let user = self.user.lock().unwrap().clone();
        self.sent(json!({ "clientDataJSON": B64.encode(client), "authenticatorData": B64.encode(data), "signature": B64.encode(mark), "userHandle": user }))
    }
    fn sent(&self, response: Value) -> String {
        json!({ "id": B64.encode(self.id), "rawId": B64.encode(self.id), "type": "public-key", "extensions": {}, "response": response }).to_string()
    }
    /// The way a member adds one, from the page that offers it.
    async fn add(&self, page: &Page<'_>) -> Reply {
        let ask = page.post("/v1/oauth/passkey/ask", &[]).await.body;
        assert_eq!(ask["authenticatorSelection"]["residentKey"], "required", "{ask}");
        page.post("/v1/oauth/passkey", &[("credential", &self.create(&ask, HOME, RP, SEEN))]).await
    }
    async fn sign_in(&self, page: &Page<'_>) -> Reply {
        let ask = page.post("/v1/oauth/passkey/ask", &[]).await.body;
        assert_eq!((ask["userVerification"].as_str(), ask["allowCredentials"].clone()), (Some("required"), json!([])), "{ask}");
        page.post("/v1/oauth/passkey", &[("credential", &self.get(&ask, HOME, RP, SEEN))]).await
    }
}

const RP: &str = "harbor.example.com";
/// Somebody was there, and showed the phone who they are.
const SEEN: u8 = 0x05;
/// Somebody was there. Nobody knows who.
const TOUCHED: u8 = 0x01;

/// A visit to Harbor's own page about signing in.
struct Visit<'a> {
    w: &'a World,
    cookie: String,
}

impl Visit<'_> {
    async fn begin<'a>(w: &'a World, came: &Reply) -> Visit<'a> {
        assert_eq!((came.status, came.headers["location"].to_str().unwrap()), (303, MINE), "{}", came.text);
        let set = came.headers["set-cookie"].to_str().unwrap();
        assert!(set.contains("HttpOnly") && set.contains("SameSite=Lax"), "{set}");
        Visit { w, cookie: set.split(';').next().unwrap().into() }
    }
    async fn show(&self) -> Reply {
        self.w.call("GET", MINE, &[("cookie", &self.cookie)], None).await
    }
    async fn act(&self, fields: &[(&str, &str)]) -> Reply {
        self.w.call("POST", MINE, &[("cookie", &self.cookie), ("origin", HOME), ("sec-fetch-site", "same-origin")], Some(fields)).await
    }
}

/// On the page, with a code by email.
async fn visit<'a>(w: &'a World, email: &str) -> Visit<'a> {
    w.run("DELETE FROM members.rate").await;
    let page = w.page(MINE).await;
    let mut came = page.by_code(email).await;
    if came.status == 200 {
        came = page.post("/v1/oauth/go-on", &[]).await;
    }
    Visit::begin(w, &came).await
}

async fn tokens(w: &World, back: &Reply) -> Value {
    let made = w.trade(&[], &back.answer()["code"]).await;
    assert_eq!(made.status, 200, "{}", made.text);
    made.body
}

async fn set(w: &World, sql: &'static str) {
    w.run(sql).await;
}

/// What stands in the way of money, if anything.
async fn money(w: &World, tokens: &Value) -> String {
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&w.app.pool).await.unwrap();
    let client =
        common::Client::new(&w.app).with("authorization", &format!("Bearer {}", text(tokens, "access_token"))).with("idempotency-key", common::A_NEW_KEY);
    let body = json!({ "club_id": club, "purpose": "store_method", "return_url": BACK });
    client.send("POST", "/v1/me/payment-pages", Some(body)).await.body["type"].as_str().unwrap_or_default().into()
}

fn stopped(kind: &str) -> bool {
    ["prove_again", "prove_better", "email_unproven"].contains(&kind)
}

/// Everything Harbor keeps, to look for what it should not.
async fn all_that_is_kept(w: &World) -> String {
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT format('%I.%I', schemaname, tablename) FROM pg_tables WHERE schemaname IN ('members', 'platform', 'people')")
            .fetch_all(&w.app.pool)
            .await
            .unwrap();
    let mut all = String::new();
    for table in tables {
        let sql = format!("SELECT coalesce(string_agg(t::text, ' '), '') FROM {table} t");
        all += &sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql)).fetch_one(&w.app.pool).await.unwrap();
    }
    all
}

/// A second adult with the same email.
async fn with_bea(w: &World) -> Uuid {
    set(w, "INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES (gen_random_uuid(), 'Bea', 'Moss', '1982-01-01')").await;
    set(w, "INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'ada@example.com' FROM people.person WHERE first_name = 'Bea'").await;
    sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Bea'").fetch_one(&w.app.pool).await.unwrap()
}

// ---------------------------------------------------------------- passkeys

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_passkey_signs_a_member_in(pool: PgPool) {
    let w = World::new(pool).await;
    let phone = Phone::new();
    let page = w.open(&[]).await;
    assert!(page.first.text.contains("/v1/pages/passkey.js"));
    let policy = page.first.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("script-src 'self'; connect-src 'self'") && !policy.contains("unsafe"), "{policy}");
    let offer = page.by_code(ADA).await;
    assert!(offer.status == 200 && offer.text.contains("Add a passkey") && offer.text.contains("Not now"), "{}", offer.text);
    let first = tokens(&w, &phone.add(&page).await).await;
    assert!(!stopped(&money(&w, &first).await));
    let told = common_mail(&w).await;
    assert!(told.contains("To: ada@example.com") && told.contains("A passkey was added"), "{told}");

    // From now on without an email, and without another offer.
    let page = w.open(&[]).await;
    let second = tokens(&w, &phone.sign_in(&page).await).await;
    assert_eq!(w.me("Bearer", &second, None).await.body["first_name"], "Ada");
    let ways: Vec<String> = sqlx::query_scalar("SELECT ways FROM members.session ORDER BY created_at DESC LIMIT 1").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(ways, ["passkey"]);
    let page = w.open(&[]).await;
    assert_eq!(page.by_code(ADA).await.status, 303);
    // Switched off, it is gone from the page and its address.
    set(&w, "UPDATE members.setting SET passkeys = false").await;
    let page = w.open(&[]).await;
    assert!(!page.first.text.contains("passkey") && page.post("/v1/oauth/passkey/ask", &[]).await.status == 404);
}

/// The newest message that is not a code.
async fn common_mail(w: &World) -> String {
    let harbor::files::Files::Folder(folder) = &w.app.files else { return String::new() };
    let mut all: Vec<_> = std::fs::read_dir(folder.join("mail")).unwrap().map(|f| f.unwrap().path()).collect();
    all.sort();
    all.iter().rev().map(|f| std::fs::read_to_string(f).unwrap()).find(|t| !t.contains("sign-in code")).unwrap_or_default()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_passkey_that_was_made_up_is_refused(pool: PgPool) {
    let w = World::new(pool).await;
    let (phone, thief) = (Phone::new(), Phone::new());
    // Making one: at a false address, for another host, without showing who it is, or for an old question.
    let page = w.open(&[]).await;
    page.by_code(ADA).await;
    let ask = async || page.post("/v1/oauth/passkey/ask", &[]).await.body;
    let old = ask().await;
    for bad in [
        phone.create(&ask().await, "https://harbor.example.org", RP, SEEN),
        phone.create(&ask().await, HOME, "example.org", SEEN),
        phone.create(&ask().await, HOME, RP, TOUCHED),
        phone.create(&old, HOME, RP, SEEN),
        "{}".into(),
        String::new(),
    ] {
        let r = page.post("/v1/oauth/passkey", &[("credential", &bad)]).await;
        assert!(r.status == 200 && r.text.contains("That did not work"), "{bad}");
    }
    assert_eq!(w.count("SELECT count(*) FROM members.passkey").await, 0);
    assert_eq!(phone.add(&page).await.status, 303);

    // Signing in. Each try uses the question up.
    let page = w.open(&[]).await;
    let other = w.open(&[]).await;
    let ask = async |p: &Page<'_>| p.post("/v1/oauth/passkey/ask", &[]).await.body;
    let theirs = ask(&other).await;
    *thief.user.lock().unwrap() = phone.user.lock().unwrap().clone();
    let mut changed: Value = serde_json::from_str(&phone.get(&ask(&page).await, HOME, RP, SEEN)).unwrap();
    changed["response"]["userHandle"] = json!(B64.encode(Uuid::new_v4().as_bytes()));
    let mut borrowed: Value = serde_json::from_str(&thief.get(&ask(&page).await, HOME, RP, SEEN)).unwrap();
    borrowed["id"] = json!(B64.encode(phone.id));
    borrowed["rawId"] = borrowed["id"].clone();
    for (what, bad) in [
        ("a false address", phone.get(&ask(&page).await, "https://harbor.example.org", RP, SEEN)),
        ("another host", phone.get(&ask(&page).await, HOME, "example.org", SEEN)),
        ("not who it is", phone.get(&ask(&page).await, HOME, RP, TOUCHED)),
        ("another browser's question", phone.get(&theirs, HOME, RP, SEEN)),
        ("a passkey nobody has", thief.get(&ask(&page).await, HOME, RP, SEEN)),
        ("another key with the same id", borrowed.to_string()),
        ("another person", changed.to_string()),
        ("an answer to making one", phone.create(&json!({ "user": { "id": "AAAA" }, "challenge": theirs["challenge"] }), HOME, RP, SEEN)),
    ] {
        *phone.user.lock().unwrap() = thief.user.lock().unwrap().clone();
        ask(&page).await;
        let r = page.post("/v1/oauth/passkey", &[("credential", &bad)]).await;
        assert!(r.status == 200 && r.text.contains("does not work here"), "{what}: {}", r.text);
    }
    // The same answer twice.
    let good = phone.get(&ask(&page).await, HOME, RP, SEEN);
    assert_eq!(page.post("/v1/oauth/passkey", &[("credential", &good)]).await.status, 303);
    for p in [&page, &other] {
        assert_ne!(p.post("/v1/oauth/passkey", &[("credential", &good)]).await.status, 303);
    }
    // A phone that counts backwards is a copy.
    phone.count.store(1, Ordering::SeqCst);
    assert_eq!(phone.sign_in(&w.open(&[]).await).await.status, 200);
    phone.count.store(100, Ordering::SeqCst);
    assert_eq!(phone.sign_in(&w.open(&[]).await).await.status, 303);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_question_for_a_passkey_is_answered_once_in_time_and_by_the_browser_that_got_it(pool: PgPool) {
    let w = World::new(pool).await;
    let phone = Phone::new();
    let ask = async |page: &Page<'_>| page.post("/v1/oauth/passkey/ask", &[]).await.body;
    let kept = "SELECT count(*) FROM members.attempt WHERE asked IS NOT NULL";
    let count = async || w.count("SELECT count(*) FROM members.passkey").await;

    // Making one: too late, from another browser, and twice.
    let (page, other) = (w.open(&[]).await, w.open(&[]).await);
    page.by_code(ADA).await;
    let late = phone.create(&ask(&page).await, HOME, RP, SEEN);
    set(&w, "UPDATE members.attempt SET asked = jsonb_set(asked, '{until}', to_jsonb(extract(epoch FROM now())::bigint - 10)) WHERE asked IS NOT NULL").await;
    assert!(page.post("/v1/oauth/passkey", &[("credential", &late)]).await.text.contains("That did not work"));
    assert_eq!((count().await, w.count(kept).await), (0, 0), "a late answer uses it up too");
    let good = phone.create(&ask(&page).await, HOME, RP, SEEN);
    let stolen = w.call("POST", "/v1/oauth/passkey", &[("cookie", &other.cookie)], Some(&[("attempt", &page.attempt), ("credential", &good)])).await;
    assert_eq!((stolen.status, count().await, w.count(kept).await), (400, 0, 1));
    assert_eq!(w.call("POST", "/v1/oauth/passkey", &[], Some(&[("attempt", &page.attempt), ("credential", &good)])).await.status, 400);
    assert_eq!(page.post("/v1/oauth/passkey", &[("credential", &good)]).await.status, 303);
    assert_eq!((count().await, w.count(kept).await), (1, 0));
    set(&w, "DELETE FROM members.passkey").await;
    assert_ne!(page.post("/v1/oauth/passkey", &[("credential", &good)]).await.status, 303);
    assert_eq!(count().await, 0, "the same answer made another one");

    // Signing in with one: the same three.
    let page = w.open(&[]).await;
    set(&w, "DELETE FROM members.handle").await;
    page.by_code(ADA).await;
    assert_eq!(phone.add(&page).await.status, 303);
    let (page, other) = (w.open(&[]).await, w.open(&[]).await);
    let late = phone.get(&ask(&page).await, HOME, RP, SEEN);
    set(&w, "UPDATE members.attempt SET asked = jsonb_set(asked, '{until}', to_jsonb(extract(epoch FROM now())::bigint - 10)) WHERE asked IS NOT NULL").await;
    assert_eq!(page.post("/v1/oauth/passkey", &[("credential", &late)]).await.status, 200);
    let good = phone.get(&ask(&page).await, HOME, RP, SEEN);
    let stolen = w.call("POST", "/v1/oauth/passkey", &[("cookie", &other.cookie)], Some(&[("attempt", &page.attempt), ("credential", &good)])).await;
    assert_eq!((stolen.status, w.count(kept).await), (400, 1));
    // Both at the same moment, and one gets in.
    let (field, live) = ([("credential", good.as_str())], w.count("SELECT count(*) FROM members.session").await);
    let (a, b) = tokio::join!(page.post("/v1/oauth/passkey", &field), page.post("/v1/oauth/passkey", &field));
    assert_eq!([a.status, b.status].iter().filter(|s| **s == 303).count(), 1);
    assert_eq!((w.count("SELECT count(*) FROM members.session").await, w.count(kept).await), (live + 1, 0));

    // The same on Harbor's own page.
    with_bea(&w).await;
    set(&w, "UPDATE people.person_contact SET value = 'bea@example.com' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Bea')").await;
    let (v, theirs) = (visit(&w, ADA).await, visit(&w, "bea@example.com").await);
    let question = async |v: &Visit<'_>| {
        w.call("POST", "/v1/oauth/my-sign-in/ask", &[("cookie", &v.cookie), ("origin", HOME), ("sec-fetch-site", "same-origin")], Some(&[])).await.body
    };
    let before = count().await;
    let another = Phone::new();
    let late = another.create(&question(&v).await, HOME, RP, SEEN);
    set(&w, "UPDATE members.visit SET asked = jsonb_set(asked, '{until}', to_jsonb(extract(epoch FROM now())::bigint - 10)) WHERE asked IS NOT NULL").await;
    assert!(v.act(&[("act", "passkey_add"), ("credential", &late)]).await.text.contains("That did not work"));
    let good = another.create(&question(&v).await, HOME, RP, SEEN);
    question(&theirs).await;
    assert!(theirs.act(&[("act", "passkey_add"), ("credential", &good)]).await.text.contains("That did not work"));
    assert_eq!(count().await, before);
    assert!(v.act(&[("act", "passkey_add"), ("credential", &good)]).await.text.contains("Your passkey is added"));
    set(&w, "DELETE FROM members.passkey").await;
    assert!(v.act(&[("act", "passkey_add"), ("credential", &good)]).await.text.contains("That did not work"));
    assert_eq!(count().await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_passkey_ends_with_what_it_stands_on(pool: PgPool) {
    let w = World::new(pool).await;
    for sql in [
        "UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE value = 'ada@example.com'",
        "UPDATE people.person_contact SET value = 'new@example.com' WHERE value = 'ada@example.com'",
        "SELECT members.end_sessions(id, 'email_objected') FROM people.person WHERE first_name = 'Ada'",
    ] {
        set(&w, "DELETE FROM members.passkey").await;
        set(&w, "DELETE FROM members.handle").await;
        let page = w.open(&[]).await;
        page.by_code(ADA).await;
        assert_eq!(Phone::new().add(&page).await.status, 303);
        let mut tx = w.app.pool.begin().await.unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM members.passkey").fetch_one(&mut *tx).await.unwrap();
        assert_eq!(left, 0, "{sql}");
        tx.rollback().await.unwrap();
    }
    // Somebody who may not come in does not come in with a passkey either.
    set(&w, "DELETE FROM members.passkey").await;
    set(&w, "DELETE FROM members.handle").await;
    let (phone, page) = (Phone::new(), w.open(&[]).await);
    page.by_code(ADA).await;
    phone.add(&page).await;
    set(&w, "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) SELECT gen_random_uuid(), id, '{sign_in}', 'x', platform.today(NULL), '{}' FROM people.person WHERE first_name = 'Ada'").await;
    let r = phone.sign_in(&w.open(&[]).await).await;
    assert!(r.status == 400 && !r.headers.contains_key("location"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_mailbox_that_others_read_is_not_enough_for_money(pool: PgPool) {
    let w = World::new(pool).await;
    // A child with the parent's email opens nothing, and changes nothing for the parent.
    let r = w.open(&[]).await.by_code(ADA).await;
    assert!(r.text.contains("Add a passkey") && !r.text.contains("Ben"));
    let bea = with_bea(&w).await;
    let pick = async |page: &Page<'_>, id: Uuid| {
        let r = page.by_code(ADA).await;
        assert!(r.text.contains("Who is signing in?") && r.text.contains("Bea Moss") && !r.text.contains("Ben Moss"), "{}", r.text);
        page.post("/v1/oauth/person", &[("person", &id.to_string())]).await
    };
    // Bea adds a passkey.
    let (phone, page) = (Phone::new(), w.open(&[]).await);
    assert!(pick(&page, bea).await.text.contains("Add a passkey"));
    assert!(!stopped(&money(&w, &tokens(&w, &phone.add(&page).await).await).await));

    // Whoever reads the mail can pick Bea, look, and do no more.
    let page = w.open(&[]).await;
    let looks = tokens(&w, &pick(&page, bea).await).await;
    assert_eq!((w.me("Bearer", &looks, None).await.status, money(&w, &looks).await.as_str()), (200, "prove_better"));
    let page = w.page(MINE).await;
    let v = Visit::begin(&w, &pick(&page, bea).await).await;
    let shown = v.show().await;
    assert!(shown.text.contains("Other members have the same email") && !shown.text.contains("Add a passkey"), "{}", shown.text);
    assert_eq!(w.call("POST", "/v1/oauth/my-sign-in/ask", &[("cookie", &v.cookie)], Some(&[])).await.status, 403);
    set(&w, "UPDATE members.setting SET password = 'alone'").await;
    let key: Uuid = sqlx::query_scalar("SELECT id FROM members.passkey").fetch_one(&w.app.pool).await.unwrap();
    for bad in [
        &[("act", "password_set"), ("password", GOOD)][..],
        &[("act", "passkey_remove"), ("id", &key.to_string())],
        &[("act", "passkey_add"), ("credential", "{}")],
    ] {
        assert!(v.act(bad).await.text.contains("Come in with your passkey"), "{bad:?}");
    }
    assert_eq!(w.count("SELECT count(*) FROM members.passkey").await, 1);
    // With the passkey, everything.
    let page = w.open(&[]).await;
    assert!(!stopped(&money(&w, &tokens(&w, &phone.sign_in(&page).await).await).await));
    // Nobody is picked who was not on the list.
    let ben: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ben'").fetch_one(&w.app.pool).await.unwrap();
    let page = w.open(&[]).await;
    assert!(pick(&page, ben).await.text.contains("Who is signing in?"));
}

// --------------------------------------------------------------- passwords

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_password_works_only_where_the_club_wants_it(pool: PgPool) {
    let w = World::new(pool).await;
    // Off until somebody turns it on.
    let page = w.open(&[]).await;
    assert!(page.post("/v1/oauth/email", &[("email", ADA)]).await.text.contains("Check your email"));
    assert_eq!(page.post("/v1/oauth/password", &[("password", GOOD)]).await.status, 400);
    let v = visit(&w, ADA).await;
    assert!(v.act(&[("act", "password_set"), ("password", GOOD)]).await.text.contains("cannot do that"));
    let staff = w.staff().await;
    let at = staff.get("/v1/member-sign-in").await.body["version"].as_i64();
    assert_eq!(staff.send("PUT", "/v1/member-sign-in", at, Some(json!({ "address": HOME, "password": "sometimes" }))).await.status, 422);
    assert_eq!(staff.send("PUT", "/v1/member-sign-in", at, Some(json!({ "address": HOME, "password": "alone" }))).await.status, 200);

    for bad in ["short", "passwordpassword", "adamossadamossadamoss", "aaaaaaaaaaaaaaaaaaaaaa"] {
        assert!(v.act(&[("act", "password_set"), ("password", bad)]).await.text.contains("role=\"alert\""), "{bad}");
    }
    assert!(v.act(&[("act", "password_set"), ("password", GOOD)]).await.text.contains("Your password is saved"));
    assert!(common_mail(&w).await.contains("password of your account was changed"));
    assert!(!all_that_is_kept(&w).await.contains(GOOD));

    let page = w.open(&[]).await;
    let asked = "SELECT count(*) FROM members.rate WHERE bucket LIKE 'codes%'";
    assert!(page.post("/v1/oauth/email", &[("email", ADA)]).await.text.contains("Your password"));
    assert_eq!(w.count(asked).await, 0, "no code unless somebody asks for one");
    let good = page.post("/v1/oauth/password", &[("password", GOOD)]).await;
    assert!(!stopped(&money(&w, &tokens(&w, &good).await).await));
    // Nobody can tell a wrong password from an email nobody has, and trying does not stop a code.
    let said = async |email: &str, tries: usize| {
        let page = w.open(&[]).await;
        page.post("/v1/oauth/email", &[("email", email)]).await;
        let mut last = String::new();
        for _ in 0..tries {
            last = page.post("/v1/oauth/password", &[("password", "not the password at all")]).await.text;
        }
        (last.replace(email, "E").replace(&page.attempt, "A"), page)
    };
    let (known, _) = said(ADA, 1).await;
    let (unknown, _) = said("nobody@example.com", 1).await;
    assert_eq!(known, unknown);
    // Tries are counted by the quarter of an hour, so all of these have to be in the same one.
    let left = 900 - chrono::Utc::now().timestamp() % 900;
    if left < 60 {
        tokio::time::sleep(std::time::Duration::from_secs(left as u64 + 1)).await;
    }
    let (many, page) = said(ADA, 6).await;
    assert!(many.contains("Too many tries"));
    assert!(page.post("/v1/oauth/password", &[("password", GOOD)]).await.text.contains("Too many tries"));
    assert_eq!(page.by_code(ADA).await.status, 303);
    // It goes with the email.
    let mut tx = w.app.pool.begin().await.unwrap();
    sqlx::query("UPDATE people.person_contact SET value = 'x@example.com' WHERE value = 'ada@example.com'").execute(&mut *tx).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM members.password").fetch_one(&mut *tx).await.unwrap(), 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_second_step_follows_the_password(pool: PgPool) {
    let w = World::new(pool).await;
    set(&w, "UPDATE members.setting SET password = 'with_code'").await;
    let v = visit(&w, ADA).await;
    assert!(v.act(&[("act", "password_set"), ("password", "m7#Vq2xL")]).await.text.contains("saved"));
    let page = w.open(&[]).await;
    page.post("/v1/oauth/email", &[("email", ADA)]).await;
    let r = page.post("/v1/oauth/password", &[("password", "m7#Vq2xL")]).await;
    assert!(r.status == 200 && r.text.contains("Check your email"), "{}", r.text);
    // Neither the next page nor a wrong code gets past it.
    assert_eq!(page.post("/v1/oauth/go-on", &[]).await.status, 400);
    assert_eq!(page.post("/v1/oauth/person", &[]).await.status, 400);
    assert_eq!(page.post("/v1/oauth/code", &[("code", "00000000")]).await.status, 200);
    let code = page.mailed().await.unwrap();
    assert_eq!(page.post("/v1/oauth/code", &[("code", &code)]).await.status, 303);
    let ways: Vec<String> = sqlx::query_scalar("SELECT ways FROM members.session").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(ways, ["password", "email"]);
}

/// Another system that knows one password, and counts how often it is asked.
struct Before {
    asked: AtomicUsize,
}
impl OldSystem for Before {
    fn who<'a>(&'a self, email: &'a str, password: &'a str, people: &'a [Uuid]) -> Later<'a, Option<Uuid>> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            Ok(people.first().copied().filter(|_| email == ADA && password == "old secret words"))
        })
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_password_of_the_system_before_is_good_once(pool: PgPool) {
    let mut w = World::new(pool).await;
    let before = Arc::new(Before { asked: AtomicUsize::new(0) });
    w.old = Some(before.clone());
    let asked = || before.asked.load(Ordering::SeqCst);
    let attempt = async |password: &str| {
        let page = w.open(&[]).await;
        page.post("/v1/oauth/email", &[("email", ADA)]).await;
        page.post("/v1/oauth/password", &[("password", password)]).await
    };
    assert_eq!((attempt("old secret words").await.status, asked()), (400, 0), "off until somebody turns it on");
    set(&w, "UPDATE members.setting SET old_password = true").await;
    assert_eq!((attempt("wrong").await.status, asked()), (200, 1));
    let good = attempt("old secret words").await;
    let first = tokens(&w, &good).await;
    assert_eq!((w.me("Bearer", &first, None).await.status, money(&w, &first).await.as_str(), asked()), (200, "prove_better", 2));
    assert!(!all_that_is_kept(&w).await.contains("old secret words"));
    // Never again, not even with the right one.
    assert_eq!((attempt("old secret words").await.status, asked()), (200, 2));
    // Guessing stops after five, for good.
    set(&w, "UPDATE members.old_password SET worked_at = NULL, tries = 1").await;
    for _ in 0..8 {
        attempt("guess").await;
    }
    assert_eq!(asked(), 6);
}

// ------------------------------------------------------- the page about it all

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_page_belongs_to_whoever_just_signed_in_there(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in(ADA, None).await;
    let bea = with_bea(&w).await;
    set(&w, "UPDATE people.person_contact SET value = 'bea@example.com' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Bea')").await;
    let theirs = w.sign_in("bea@example.com", None).await;
    let v = visit(&w, ADA).await;
    let shown = v.show().await;
    assert!(shown.text.contains("Ada Moss") && shown.text.contains("Tidewater website") && !shown.text.contains("bea@"), "{}", shown.text);
    assert!(shown.headers["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));

    // A form on another site, with or without the cookie that a browser would not send.
    let everywhere = [("act", "everywhere")];
    for headers in [
        vec![("cookie", v.cookie.as_str()), ("sec-fetch-site", "cross-site")],
        vec![("cookie", v.cookie.as_str()), ("sec-fetch-site", "same-site")],
        vec![("cookie", v.cookie.as_str()), ("origin", "https://www.example.com")],
        vec![("cookie", v.cookie.as_str()), ("origin", "null")],
        vec![],
    ] {
        w.call("POST", MINE, &headers, Some(&everywhere)).await;
        assert_eq!(w.me("Bearer", &ada, None).await.status, 200, "{headers:?}");
    }
    // An app's token, or the cookie of a sign-in that is not finished, does nothing here.
    let bearer = format!("Bearer {}", text(&ada, "access_token"));
    assert!(!w.call("GET", MINE, &[("authorization", &bearer)], None).await.text.contains("Ada Moss"));

    // Somebody else's things stay.
    let place: Uuid = sqlx::query_scalar("SELECT id FROM members.session WHERE person_id = $1").bind(bea).fetch_one(&w.app.pool).await.unwrap();
    assert!(v.act(&[("act", "place_end"), ("id", &place.to_string())]).await.text.contains("gone already"));
    assert_eq!(w.me("Bearer", &theirs, None).await.status, 200);
    let mine: Uuid = sqlx::query_scalar("SELECT id FROM members.session WHERE person_id <> $1").bind(bea).fetch_one(&w.app.pool).await.unwrap();
    assert!(v.act(&[("act", "place_end"), ("id", &mine.to_string())]).await.text.contains("Signed out there"));
    assert_eq!(w.me("Bearer", &ada, None).await.status, 401);

    // Everywhere is also here.
    let ada = w.sign_in(ADA, None).await;
    assert!(v.act(&everywhere).await.text.contains("signed out everywhere"));
    assert_eq!((w.me("Bearer", &ada, None).await.status, w.me("Bearer", &theirs, None).await.status), (401, 200));
    assert!(!v.show().await.text.contains("Ada Moss"));
    // Ten minutes, and a member the club signs out is out here too.
    let v = visit(&w, ADA).await;
    set(&w, "UPDATE members.visit SET expires_at = now()").await;
    assert!(!v.show().await.text.contains("Ada Moss"));
    let v = visit(&w, ADA).await;
    set(&w, "SELECT members.end_sessions(id, 'by_staff') FROM people.person WHERE first_name = 'Ada'").await;
    assert!(!v.show().await.text.contains("Ada Moss"));
    // Nobody new is made here.
    let page = w.page(MINE).await;
    page.post("/v1/oauth/email", &[("email", "nobody@example.com")]).await;
    assert!(page.mailed().await.is_none());
}

// --------------------------------------------------- another company's app

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_company_gets_what_the_member_agreed_to(pool: PgPool) {
    let w = World::new(pool).await;
    set(&w, "UPDATE members.setting SET passkeys = false").await;
    let staff = w.staff().await;
    let path = format!("/v1/apps/{}/proof", w.id);
    let before = w.sign_in(ADA, None).await;
    let at = staff.get(&path).await.body["version"].as_i64();
    assert_eq!(staff.send("PUT", &path, at, Some(json!({ "run_by": "Example Fitness <Ltd>", "needs_key": false }))).await.status, 200);
    assert_eq!(w.me("Bearer", &before, None).await.status, 401, "they agreed to the club having it");

    let page = w.open(&[("scope", "profile")]).await;
    let asked = page.by_code(ADA).await;
    assert!(asked.status == 200 && asked.text.contains("Example Fitness &lt;Ltd&gt;") && !asked.text.contains("Your balance"), "{}", asked.text);
    let no = page.post("/v1/oauth/go-on", &[("agree", "no")]).await.answer();
    assert_eq!((no["error"].as_str(), no["state"].as_str(), no["iss"].as_str()), ("access_denied", "st&1", HOME));
    assert_eq!(page.post("/v1/oauth/go-on", &[("agree", "yes")]).await.status, 400);
    // Asked again and again until they say yes, and never let through for saying nothing.
    let page = w.open(&[("scope", "profile")]).await;
    page.by_code(ADA).await;
    assert!(page.post("/v1/oauth/go-on", &[]).await.text.contains("Let Tidewater website in?"));
    let got = tokens(&w, &page.post("/v1/oauth/go-on", &[("agree", "yes")]).await).await;
    assert_eq!(got["scope"], "profile");
    // Not a second time for the same, and again for more.
    assert_eq!(w.open(&[("scope", "profile")]).await.by_code(ADA).await.status, 303);
    assert!(w.open(&[("scope", "profile billing")]).await.by_code(ADA).await.text.contains("Your balance"));
    // Somebody who has not proven who they are agrees to nothing.
    let page = w.open(&[]).await;
    assert_eq!(page.post("/v1/oauth/go-on", &[("agree", "yes")]).await.status, 400);

    let v = visit(&w, ADA).await;
    assert!(v.show().await.text.contains("Apps of other companies"));
    let id = w.id.to_string();
    v.act(&[("act", "app_end"), ("id", &id)]).await;
    assert_eq!((w.me("Bearer", &got, None).await.status, w.refresh(&[], &got).await.status), (401, 400));
    assert!(w.open(&[("scope", "profile")]).await.by_code(ADA).await.text.contains("Let Tidewater website in?"));
}

// --------------------------------------------------------------- providers

async fn with_provider(w: &World, name: &str) -> (Provider, String) {
    let (p, staff) = (Provider::start().await, w.staff().await);
    let body = json!({ "name": name, "issuer": p.issuer, "client_id": CLIENT, "client_secret": SECRET });
    let made = staff.post("/v1/member-sign-in/providers", body).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let all = staff.get("/v1/member-sign-in/providers").await.body;
    let id = made.body["id"].as_str().unwrap().to_string();
    let it = all.as_array().unwrap().iter().find(|a| a["id"] == id.as_str()).unwrap();
    assert_eq!((it["state"].as_str(), it["return_address"].as_str()), (Some("on"), Some("https://harbor.example.com/v1/oauth/back")), "{it}");
    (p, id)
}

/// The address the provider sends the browser back to.
async fn leave(page: &Page<'_>, p: &Provider, id: &str) -> String {
    let r = page.get(&format!("/v1/oauth/provider?attempt={}&provider={id}", page.attempt)).await;
    let to = r.headers["location"].to_str().unwrap();
    assert!(to.starts_with(&p.issuer) && to.contains("scope=openid&"), "{to}");
    let (state, code) = p.visit(to);
    format!("/v1/oauth/back?state={state}&code={code}")
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_provider_says_who_and_the_club_says_which_member(pool: PgPool) {
    let w = World::new(pool).await;
    set(&w, "UPDATE members.setting SET passkeys = false").await;
    let (p, id) = with_provider(&w, "Example Mail").await;
    // The email it sends is the member's, and still opens nothing by itself.
    p.person(json!({ "sub": "u-1", "email": ADA, "email_verified": true }));
    let page = w.open(&[]).await;
    assert!(page.first.text.contains("Continue with Example Mail"));
    let back = leave(&page, &p, &id).await;
    let r = page.get(&back).await;
    assert!(r.status == 200 && r.text.contains("One more step") && !r.text.contains(ADA), "{}", r.text);
    assert_eq!(page.get(&back).await.status, 400, "an answer is good once");
    assert_eq!(page.by_code(ADA).await.status, 303);
    assert_eq!(w.count("SELECT count(*) FROM members.identity").await, 1);
    // From then on by itself, whatever email it sends.
    p.person(json!({ "sub": "u-1", "email": "other@example.com" }));
    let page = w.open(&[]).await;
    let made = tokens(&w, &page.get(&leave(&page, &p, &id).await).await).await;
    assert_eq!(w.me("Bearer", &made, None).await.body["first_name"], "Ada");
    assert!(!stopped(&money(&w, &made).await));
    // Somebody else there is somebody else here.
    p.person(json!({ "sub": "u-2", "email": ADA }));
    let page = w.open(&[]).await;
    assert!(page.get(&leave(&page, &p, &id).await).await.text.contains("One more step"));
    // Taken away, it asks for the email once more.
    let v = visit(&w, ADA).await;
    let link: Uuid = sqlx::query_scalar("SELECT id FROM members.identity").fetch_one(&w.app.pool).await.unwrap();
    assert!(v.act(&[("act", "account_remove"), ("id", &link.to_string())]).await.text.contains("no longer signs you in"));
    p.person(json!({ "sub": "u-1" }));
    let page = w.open(&[]).await;
    assert!(page.get(&leave(&page, &p, &id).await).await.text.contains("One more step"));
    let staff = w.staff().await;
    assert_eq!(staff.send("DELETE", &format!("/v1/member-sign-in/providers/{id}"), None, None).await.status, 204);
    assert!(!w.open(&[]).await.first.text.contains("Example Mail"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_of_one_provider_is_no_good_for_another(pool: PgPool) {
    let w = World::new(pool).await;
    set(&w, "UPDATE members.setting SET passkeys = false").await;
    let (p, id) = with_provider(&w, "Example Mail").await;
    let (evil, other) = with_provider(&w, "Other").await;
    // Ada is linked at the first one.
    p.person(json!({ "sub": "u-1" }));
    let page = w.open(&[]).await;
    page.get(&leave(&page, &p, &id).await).await;
    assert_eq!(page.by_code(ADA).await.status, 303);

    // The same id at the other one is not Ada.
    evil.person(json!({ "sub": "u-1" }));
    let page = w.open(&[]).await;
    assert!(page.get(&leave(&page, &evil, &other).await).await.text.contains("One more step"));
    // One that says it is the first, with its own key.
    evil.person(json!({ "sub": "u-1", "iss": p.issuer }));
    let page = w.open(&[]).await;
    assert!(page.get(&leave(&page, &evil, &other).await).await.text.contains("did not sign you in"));
    // The first one's code brought back on the way that went to the other, and the name in the answer.
    let page = w.open(&[]).await;
    let (good, theirs) = (leave(&page, &p, &id).await, leave(&page, &evil, &other).await);
    let part = |from: &str, name: &str| from.split(['?', '&']).find_map(|x| x.strip_prefix(&format!("{name}="))).unwrap().to_string();
    let mixed = format!("/v1/oauth/back?state={}&code={}", part(&theirs, "state"), part(&good, "code"));
    assert!(page.get(&mixed).await.text.contains("did not sign you in"));
    assert!(page.get(&format!("{good}&iss={}", evil.issuer)).await.text.contains("somewhere else"));

    for (what, says) in [("another program", json!({ "aud": "x" })), ("another trip", json!({ "nonce": "x" })), ("long over", json!({ "exp": 1 }))] {
        p.person(says);
        let page = w.open(&[]).await;
        assert!(page.get(&leave(&page, &p, &id).await).await.text.contains("did not sign you in"), "{what}");
    }
    p.person(json!({ "sub": "u-1" }));
    p.says.lock().unwrap().shared_secret = true;
    let page = w.open(&[]).await;
    assert!(page.get(&leave(&page, &p, &id).await).await.text.contains("did not sign you in"));
    p.says.lock().unwrap().shared_secret = false;

    // Somebody who sends a member the end of their own trip, so that the member works in their account.
    let thief = w.open(&[]).await;
    let back = leave(&thief, &p, &id).await;
    let victim = w.open(&[]).await;
    assert_eq!(victim.get(&back).await.status, 400);
    assert_eq!(w.call("GET", &back, &[], None).await.status, 400);
    // No code, and one that was refused there.
    let page = w.open(&[]).await;
    let state = part(&leave(&page, &p, &id).await, "state");
    assert!(page.get(&format!("/v1/oauth/back?state={state}&error=access_denied")).await.text.contains("did not sign you in"));
    assert_eq!(page.get("/v1/oauth/back?state=x&code=y").await.status, 400);
    assert_eq!(page.get("/v1/oauth/back").await.status, 400);

    // Whoever reads Bea's mail does not get a lasting way in for money by linking their own account.
    let bea = with_bea(&w).await;
    set(&w, "UPDATE members.setting SET passkeys = true").await;
    let (phone, page) = (Phone::new(), w.open(&[]).await);
    page.by_code(ADA).await;
    page.post("/v1/oauth/person", &[("person", &bea.to_string())]).await;
    phone.add(&page).await;
    p.person(json!({ "sub": "u-9" }));
    let page = w.open(&[]).await;
    page.get(&leave(&page, &p, &id).await).await;
    page.by_code(ADA).await;
    assert_eq!(page.post("/v1/oauth/person", &[("person", &bea.to_string())]).await.status, 303);
    assert_eq!(w.count("SELECT count(*) FROM members.identity WHERE subject = 'u-9'").await, 0);
}

// ------------------------------------------------------ a club's own sign-in

const EXCHANGE: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const JWT: &str = "urn:ietf:params:oauth:token-type:jwt";
const ISSUER: &str = "https://login.example.com";

/// The club's own sign-in.
struct Own {
    key: Device,
}
impl Own {
    fn token(&self, head: Value, claims: Value) -> String {
        let now = chrono::Utc::now().timestamp();
        let mut all = json!({ "iss": ISSUER, "aud": HOME, "sub": "m-1", "iat": now, "exp": now + 300, "jti": Uuid::new_v4(), "auth_time": now });
        for (name, value) in claims.as_object().unwrap() {
            if value.is_null() {
                all.as_object_mut().unwrap().remove(name)
            } else {
                all.as_object_mut().unwrap().insert(name.clone(), value.clone())
            };
        }
        let mut h = json!({ "alg": "ES256", "kid": "k1", "typ": "JWT" });
        h.as_object_mut().unwrap().extend(head.as_object().unwrap().clone());
        self.key.sign(&h, &all)
    }
    fn keys(&self) -> Value {
        let mut key = self.key.jwk();
        key["kid"] = json!("k1");
        json!({ "keys": [key] })
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_brings_its_own_sign_in(pool: PgPool) {
    let w = World::new(pool).await;
    let (own, staff) = (Own { key: Device::new() }, w.staff().await);
    let path = format!("/v1/apps/{}/own-sign-in", w.id);
    let body = json!({ "issuer": ISSUER, "keys": own.keys() });
    assert_eq!(staff.send("PUT", &path, None, Some(body.clone())).await.status, 409, "an app without a secret has no server");
    let secret = staff.post(&format!("/v1/apps/{}/secret", w.id), json!({})).await.body["secret"].as_str().unwrap().to_string();
    let saved = staff.send("PUT", &path, None, Some(body.clone())).await;
    assert_eq!((saved.status.as_u16(), saved.body["audience"].as_str()), (200, Some(HOME)), "{}", saved.body);
    let swap = async |token: &str| {
        w.run("DELETE FROM members.rate").await;
        w.token(&[], &[("client_secret", &secret), ("grant_type", EXCHANGE), ("subject_token_type", JWT), ("subject_token", token)]).await
    };
    let good = || own.token(json!({}), json!({}));
    // Nobody is found by an email, whoever signs it.
    let r = swap(&own.token(json!({}), json!({ "email": ADA }))).await;
    assert_eq!((r.status, r.error()), (400, "link_needed"));

    // Linked once by the member.
    let code = w.code(ADA, &[]).await["code"].clone();
    let fields = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", BACK),
        ("code_verifier", common::members::VERIFIER),
        ("client_secret", &secret),
    ];
    let ada = w.token(&[], &fields).await.body;
    let me = common::Client::new(&w.app).with("authorization", &format!("Bearer {}", text(&ada, "access_token")));
    let link = async |token: String| me.send("POST", "/v1/me/identity", Some(json!({ "token": token }))).await;
    assert_eq!(link(own.token(json!({}), json!({ "aud": "x" }))).await.status, 400);
    let linking = good();
    assert_eq!(link(linking.clone()).await.status, 204);
    assert!(!all_that_is_kept(&w).await.contains(&linking));
    assert_eq!(swap(&linking).await.error(), "invalid_grant", "one that was used to link signs nobody in");

    let token = good();
    let made = swap(&token).await;
    assert_eq!((made.status, made.body["issued_token_type"].as_str()), (200, Some("urn:ietf:params:oauth:token-type:access_token")), "{}", made.text);
    assert_eq!(w.me("Bearer", &made.body, None).await.body["first_name"], "Ada");
    assert!(!stopped(&money(&w, &made.body).await));
    assert_eq!(swap(&token).await.error(), "invalid_grant", "once");
    let at_once = good();
    let all = futures_util::future::join_all((0..6).map(|_| swap(&at_once))).await;
    assert_eq!(all.iter().filter(|r| r.status == 200).count(), 1);

    let now = chrono::Utc::now().timestamp();
    let (none, hs) = {
        let part = |alg: &str| {
            let token = own.token(json!({ "alg": alg }), json!({}));
            token.rsplit_once('.').unwrap().0.to_string()
        };
        let text = part("HS256");
        let key = aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, own.key.pair.public_key().as_ref());
        (format!("{}.", part("none")), format!("{text}.{}", B64.encode(aws_lc_rs::hmac::sign(&key, text.as_bytes()))))
    };
    for (what, bad) in [
        ("none", none),
        ("a shared secret", hs),
        ("another algorithm", own.token(json!({ "alg": "RS256" }), json!({}))),
        ("another key", Own { key: Device::new() }.token(json!({}), json!({}))),
        ("an unknown key", own.token(json!({ "kid": "k2" }), json!({}))),
        ("a key it brings along", Own { key: Device::new() }.token(json!({ "kid": "k2", "jwk": Device::new().jwk() }), json!({}))),
        ("a proof", own.token(json!({ "typ": "dpop+jwt" }), json!({}))),
        ("an access token", own.token(json!({ "typ": "at+jwt" }), json!({}))),
        ("another issuer", own.token(json!({}), json!({ "iss": "https://login.example.org" }))),
        ("another place", own.token(json!({}), json!({ "aud": "https://www.example.com" }))),
        ("several places", own.token(json!({}), json!({ "aud": [HOME, "https://www.example.com"] }))),
        ("over", own.token(json!({}), json!({ "iat": now - 300, "exp": now - 120 }))),
        ("not yet", own.token(json!({}), json!({ "nbf": now + 300 }))),
        ("from the future", own.token(json!({}), json!({ "iat": now + 300, "exp": now + 600 }))),
        ("good for a day", own.token(json!({}), json!({ "exp": now + 86_400 }))),
        ("no id", own.token(json!({}), json!({ "jti": null }))),
        ("nobody", own.token(json!({}), json!({ "sub": "" }))),
        ("without an end", own.token(json!({}), json!({ "exp": null }))),
        ("nothing", "x".into()),
    ] {
        let r = swap(&bad).await;
        assert_eq!((r.status, r.error()), (400, "invalid_grant"), "{what}: {}", r.text);
    }
    // Without the secret, from another app, and as another kind of token.
    let fields = |token: &'static str| [("grant_type", EXCHANGE), ("subject_token_type", token)];
    assert_eq!(w.token(&[], &[("grant_type", EXCHANGE), ("subject_token_type", JWT), ("subject_token", &good())]).await.status, 401);
    let mut other = fields("urn:ietf:params:oauth:token-type:access_token").to_vec();
    let token = good();
    other.extend([("client_secret", secret.as_str()), ("subject_token", token.as_str())]);
    assert_eq!(w.token(&[], &other).await.error(), "invalid_request");
    let (id, key) = w.site("Other").await;
    let theirs = staff.post(&format!("/v1/apps/{id}/secret"), json!({})).await.body["secret"].as_str().unwrap().to_string();
    let form = [("client_id", key.as_str()), ("client_secret", &theirs), ("grant_type", EXCHANGE), ("subject_token_type", JWT), ("subject_token", &token)];
    assert_eq!(w.call("POST", "/v1/oauth/token", &[], Some(&form)).await.error(), "unauthorized_client");

    // Money goes by when they typed something there, and not by when the token was signed.
    for claims in [json!({ "auth_time": now - 3600 }), json!({ "auth_time": null })] {
        let old = swap(&own.token(json!({}), claims)).await.body;
        assert_eq!((w.me("Bearer", &old, None).await.status, money(&w, &old).await.as_str()), (200, "prove_again"));
    }
    // One account is one member.
    with_bea(&w).await;
    set(&w, "UPDATE people.person_contact SET value = 'bea@example.com' WHERE person_id = (SELECT id FROM people.person WHERE first_name = 'Bea')").await;
    let code = w.code("bea@example.com", &[]).await["code"].clone();
    let fields = [
        ("grant_type", "authorization_code"),
        ("code", code.as_str()),
        ("redirect_uri", BACK),
        ("code_verifier", common::members::VERIFIER),
        ("client_secret", &secret),
    ];
    let bea = w.token(&[], &fields).await.body;
    let theirs = common::Client::new(&w.app).with("authorization", &format!("Bearer {}", text(&bea, "access_token")));
    assert_eq!(theirs.send("POST", "/v1/me/identity", Some(json!({ "token": good() }))).await.status, 409);
    // It goes with the email, and with the setting.
    let live = swap(&good()).await.body;
    let mut tx = w.app.pool.begin().await.unwrap();
    sqlx::query("UPDATE people.person_contact SET value = 'x@example.com' WHERE value = 'ada@example.com'").execute(&mut *tx).await.unwrap();
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM members.identity").fetch_one(&mut *tx).await.unwrap(), 0);
    drop(tx);
    assert_eq!(staff.send("DELETE", &path, None, None).await.status, 204);
    assert_eq!((w.me("Bearer", &live, None).await.status, swap(&good()).await.error()), (401, "unauthorized_client"));
}

/// An app of the club with a secret and the club's own sign-in, and Ada's account there linked to her.
struct Linked {
    own: Own,
    secret: String,
    staff: common::Browser,
    path: String,
}

impl Linked {
    async fn new(w: &World) -> Linked {
        let (own, staff) = (Own { key: Device::new() }, w.staff().await);
        let secret = staff.post(&format!("/v1/apps/{}/secret", w.id), json!({})).await.body["secret"].as_str().unwrap().to_string();
        let it = Linked { own, secret, staff, path: format!("/v1/apps/{}/own-sign-in", w.id) };
        assert_eq!(it.keys(it.own.keys()).await, 200);
        it.link(w).await;
        it
    }
    async fn keys(&self, keys: Value) -> u16 {
        self.staff.send("PUT", &self.path, None, Some(json!({ "issuer": ISSUER, "keys": keys }))).await.status.as_u16()
    }
    /// Signed in with a code by email.
    async fn ada(&self, w: &World) -> Value {
        let page = w.open(&[]).await;
        let mut back = page.by_code(ADA).await;
        for _ in 0..2 {
            if back.status == 200 {
                let offered = back.text.contains("data-passkey=\"new\"");
                back = page.post("/v1/oauth/go-on", if offered { &[] } else { &[("agree", "yes")] }).await;
            }
        }
        let code = back.answer()["code"].clone();
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", BACK),
            ("code_verifier", common::members::VERIFIER),
            ("client_secret", &self.secret),
        ];
        w.token(&[], &fields).await.body
    }
    async fn link(&self, w: &World) {
        let ada = self.ada(w).await;
        let me = common::Client::new(&w.app).with("authorization", &format!("Bearer {}", text(&ada, "access_token")));
        let r = me.send("POST", "/v1/me/identity", Some(json!({ "token": self.own.token(json!({}), json!({})) }))).await;
        assert_eq!(r.status, 204, "{}", r.body);
    }
    async fn swap(&self, w: &World, more: &[(&str, &str)]) -> Reply {
        w.run("DELETE FROM members.rate").await;
        let token = self.own.token(json!({}), json!({}));
        let mut all = vec![("client_secret", self.secret.as_str()), ("grant_type", EXCHANGE), ("subject_token_type", JWT), ("subject_token", &token)];
        all.extend_from_slice(more);
        w.token(&[], &all).await
    }
    /// Says which company runs the app.
    async fn run_by(&self, w: &World, company: &str) {
        let path = format!("/v1/apps/{}/proof", w.id);
        let at = self.staff.get(&path).await.body["version"].as_i64();
        assert_eq!(self.staff.send("PUT", &path, at, Some(json!({ "run_by": company, "needs_key": false }))).await.status, 200);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_company_gets_with_its_own_sign_in_what_the_member_agreed_to(pool: PgPool) {
    let w = World::new(pool).await;
    let it = Linked::new(&w).await;
    assert_eq!(it.swap(&w, &[]).await.status, 200, "the club's own app needs no consent");
    // Another company takes the app over. Nobody has agreed to it, and what was set up for the one before is gone.
    it.run_by(&w, "Example Fitness").await;
    assert_ne!(it.swap(&w, &[]).await.status, 200);
    assert_eq!(w.count("SELECT (SELECT count(*) FROM members.identity) + (SELECT count(*) FROM members.own_sign_in)").await, 0);

    assert_eq!(it.keys(it.own.keys()).await, 200);
    it.link(&w).await;
    set(&w, "UPDATE members.consent SET scopes = '{profile}'").await;
    let made = it.swap(&w, &[]).await;
    assert_eq!((made.status, made.body["scope"].as_str()), (200, Some("profile")), "{}", made.text);
    let more = it.swap(&w, &[("scope", "profile billing")]).await;
    assert_eq!((more.status, more.error()), (400, "consent_needed"), "{}", more.text);
    set(&w, "DELETE FROM members.consent").await;
    assert_eq!(it.swap(&w, &[]).await.error(), "consent_needed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_app_that_was_taken_back_stays_out(pool: PgPool) {
    let w = World::new(pool).await;
    let it = Linked::new(&w).await;
    it.run_by(&w, "Example Fitness").await;
    it.keys(it.own.keys()).await;
    it.link(&w).await;
    let live = it.swap(&w, &[]).await.body;
    assert_eq!(w.me("Bearer", &live, None).await.status, 200);
    let v = visit(&w, ADA).await;
    assert!(v.act(&[("act", "app_end"), ("id", &w.id.to_string())]).await.text.contains("can no longer see anything"));
    // At the very next request, whatever the app tries.
    assert_eq!(w.me("Bearer", &live, None).await.status, 401);
    let again = it.swap(&w, &[]).await;
    assert_eq!((again.status, w.count("SELECT count(*) FROM members.identity").await), (400, 0), "{}", again.text);
    // Agreeing once more does not bring the link back by itself.
    it.ada(&w).await;
    assert_eq!(it.swap(&w, &[]).await.error(), "link_needed");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_signing_key_that_is_taken_out_ends_what_it_signed(pool: PgPool) {
    let w = World::new(pool).await;
    let it = Linked::new(&w).await;
    let (own, by_code) = (it.swap(&w, &[]).await.body, it.ada(&w).await);
    let mut next = Device::new().jwk();
    next["kid"] = json!("k2");
    let mut both = it.own.keys();
    both["keys"].as_array_mut().unwrap().push(next.clone());
    assert_eq!(it.keys(both).await, 200);
    assert_eq!(w.me("Bearer", &own, None).await.status, 200, "a second key ends nothing");
    // The same name for another key is another key.
    next["kid"] = json!("k1");
    assert_eq!(it.keys(json!({ "keys": [next] })).await, 200);
    assert_eq!((w.me("Bearer", &own, None).await.status, w.me("Bearer", &by_code, None).await.status), (401, 200));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_exchange_does_not_outlive_what_ends_at_the_same_moment(pool: PgPool) {
    let w = World::new(pool).await;
    let it = Linked::new(&w).await;
    set(&w, "UPDATE members.session SET ended_at = now(), ended_why = 'by_member'").await;
    for sql in [
        "UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE value = 'ada@example.com' AND person_id = (SELECT id FROM people.person WHERE first_name = 'Ada')",
        "WITH a AS (UPDATE members.app SET ended_at = now() RETURNING id) UPDATE members.session SET ended_at = now(), ended_why = 'app_ended' WHERE app_id IN (SELECT id FROM a) AND ended_at IS NULL",
    ] {
        let mut tx = w.app.pool.begin().await.unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        let end = async {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            tx.commit().await.unwrap();
        };
        let (made, ()) = tokio::join!(it.swap(&w, &[]), end);
        assert_ne!(made.status, 200, "{sql}: {}", made.text);
        assert_eq!(w.count("SELECT count(*) FROM members.session WHERE ended_at IS NULL").await, 0, "{sql}");
        set(&w, "UPDATE people.person_contact SET ended_at = NULL WHERE value = 'ada@example.com'").await;
        set(&w, "INSERT INTO members.identity (id, person_id, email, app_id, issuer, subject) SELECT gen_random_uuid(), p.id, 'ada@example.com', a.id, 'https://login.example.com', 'm-1' FROM people.person p, members.app a WHERE p.first_name = 'Ada' ON CONFLICT DO NOTHING").await;
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn another_password_ends_the_other_sign_ins(pool: PgPool) {
    let w = World::new(pool).await;
    set(&w, "UPDATE members.setting SET password = 'alone'").await;
    let (first, second) = (visit(&w, ADA).await, visit(&w, ADA).await);
    let ada = w.sign_in(ADA, None).await;
    assert!(first.act(&[("act", "password_set"), ("password", GOOD)]).await.text.contains("saved"));
    assert_eq!(w.me("Bearer", &ada, None).await.status, 200, "a first password takes nothing away");
    for fields in [&[("act", "password_set"), ("password", "copper violin meadow ferry")][..], &[("act", "password_remove")]] {
        set(&w, "DELETE FROM members.rate").await;
        let ada = w.sign_in(ADA, None).await;
        assert_eq!(first.act(fields).await.status, 200);
        assert_eq!(w.me("Bearer", &ada, None).await.status, 401, "{fields:?}");
        assert_eq!((first.show().await.status, second.show().await.text.contains("Ada Moss")), (200, false), "this one is kept");
        assert!(first.show().await.text.contains("Ada Moss"));
    }
}

// ------------------------------------------------- one kind of token for another

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_route_takes_a_token_that_is_not_for_it(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in(ADA, None).await;
    let staff = w.staff().await;
    let secret = staff.post(&format!("/v1/apps/{}/secret", w.id), json!({})).await.body["secret"].as_str().unwrap().to_string();
    let api_key = harbor::auth::create_key(&w.app.pool, "test", &["people.read".to_string(), "people.write".to_string()]).await.unwrap();
    let (access, refresh) = (text(&ada, "access_token").to_string(), text(&ada, "refresh_token").to_string());
    let visit = visit(&w, ADA).await.cookie;
    let session = format!("harbor={}", staff.token());
    let bearer = |t: &str| ("authorization", format!("Bearer {t}"));
    // What opens nothing on the routes of members, of staff and of publishable keys.
    let on_members = [
        bearer(&refresh),
        bearer(&secret),
        bearer(&api_key),
        bearer(&w.key),
        bearer(&staff.token()),
        bearer(""),
        ("authorization", format!("DPoP {access}")),
        ("authorization", format!("Basic {access}")),
        ("authorization", access.clone()),
        ("x-api-key", api_key.clone()),
        ("x-api-key", access.clone()),
        ("x-harbor-key", w.key.clone()),
        ("cookie", session.clone()),
        ("cookie", visit.clone()),
        ("cookie", format!("harbor={access}")),
    ];
    let on_staff = [
        bearer(&access),
        bearer(&refresh),
        bearer(&secret),
        bearer(&api_key),
        ("x-api-key", access.clone()),
        ("x-api-key", refresh.clone()),
        ("x-api-key", secret.clone()),
        ("x-api-key", w.key.clone()),
        ("cookie", format!("harbor={access}")),
        ("cookie", visit.clone()),
    ];
    let on_public =
        [bearer(&access), ("x-harbor-key", access.clone()), ("x-harbor-key", secret.clone()), ("x-harbor-key", api_key.clone()), ("cookie", session.clone())];
    let open = ["/v1/health", "/v1/oauth/", "/v1/session", "/.well-known/"];
    let spec = serde_json::to_value(harbor::app::openapi()).unwrap();
    let mut asked = 0;
    for (path, methods) in spec["paths"].as_object().unwrap() {
        if open.iter().any(|o| path.starts_with(o)) {
            continue;
        }
        let sent: &[(&str, String)] = if path == "/v1/me" || path.starts_with("/v1/me/") {
            &on_members
        } else if path.starts_with("/v1/public/") {
            &on_public
        } else {
            &on_staff
        };
        let filled = path.split('/').map(|p| if p.starts_with('{') { Uuid::nil().to_string() } else { p.into() }).collect::<Vec<_>>().join("/");
        for (method, about) in methods.as_object().unwrap() {
            if about["security"] == json!([]) {
                continue;
            }
            for (name, value) in sent {
                let client = common::Client::new(&w.app).with(name, value).with("x-harbor-request", "1").with("if-match", "\"1\"");
                let r = client.send(&method.to_uppercase(), &filled, if method == "get" { None } else { Some(json!({})) }).await;
                assert_eq!(r.status, 401, "{method} {path} with {name}: {}", r.body);
                asked += 1;
            }
        }
    }
    assert!(asked > 1000, "{asked}");
}

// ---------------------------------------- what is kept after somebody was signed out

const OUT: &str = "SELECT members.end_sessions(id, 'by_staff') FROM people.person WHERE first_name = 'Ada'";

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_way_in_is_kept_for_somebody_who_was_signed_out_in_the_meantime(pool: PgPool) {
    let w = World::new(pool).await;
    // A passkey that was asked for before.
    let (phone, page) = (Phone::new(), w.open(&[]).await);
    assert!(page.by_code(ADA).await.text.contains("Add a passkey"));
    let ask = page.post("/v1/oauth/passkey/ask", &[]).await.body;
    set(&w, OUT).await;
    let r = page.post("/v1/oauth/passkey", &[("credential", &phone.create(&ask, HOME, RP, SEEN))]).await;
    assert_eq!((r.status, w.count("SELECT count(*) FROM members.passkey").await), (400, 0), "{}", r.text);
    let asked = "SELECT count(*) FROM platform.audit_log WHERE action = 'member.sign_in_refused' AND after->>'reason' LIKE 'they were signed out%'";
    assert_eq!(w.count(asked).await, 1);
    // And one that is asked for after.
    set(&w, "UPDATE members.handle SET offered_at = NULL").await;
    let page = w.open(&[]).await;
    assert!(page.by_code(ADA).await.text.contains("Add a passkey"));
    set(&w, OUT).await;
    assert_eq!(page.post("/v1/oauth/passkey/ask", &[]).await.status, 400);

    // An account somewhere else, on the page that asks who it is.
    set(&w, "UPDATE members.setting SET passkeys = false").await;
    with_bea(&w).await;
    let ada: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = 'Ada'").fetch_one(&w.app.pool).await.unwrap();
    let (p, id) = with_provider(&w, "Example Mail").await;
    p.person(json!({ "sub": "u-1" }));
    let page = w.open(&[]).await;
    page.get(&leave(&page, &p, &id).await).await;
    assert!(page.by_code(ADA).await.text.contains("Who is signing in?"));
    set(&w, OUT).await;
    assert_eq!(page.post("/v1/oauth/person", &[("person", &ada.to_string())]).await.status, 400);
    assert_eq!(w.count("SELECT count(*) FROM members.identity").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_agrees_to_an_app_after_they_were_signed_out(pool: PgPool) {
    let w = World::new(pool).await;
    set(&w, "UPDATE members.setting SET passkeys = false").await;
    set(&w, "UPDATE members.app SET run_by = 'Example Fitness'").await;
    let page = w.open(&[]).await;
    assert!(page.by_code(ADA).await.text.contains("Example Fitness"));
    set(&w, OUT).await;
    assert_eq!(page.post("/v1/oauth/go-on", &[("agree", "yes")]).await.status, 400);
    assert_eq!(w.count("SELECT count(*) FROM members.consent").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_more_than_four_with_one_email_have_a_password(pool: PgPool) {
    let w = World::new(pool).await;
    set(&w, "UPDATE members.setting SET password = 'alone', passkeys = false").await;
    let hash = "'$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21l$c29tZWhhc2hzb21laGFzaHNvbWVoYXNoc29tZWhhc2g'";
    for n in 0..8 {
        let sql = format!(
            "WITH p AS (INSERT INTO people.person (id, first_name, last_name, birth_date) VALUES (gen_random_uuid(), 'No{n}', 'Moss', '1980-01-01') RETURNING id),
               c AS (INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', '{ADA}' FROM p)
             INSERT INTO members.password (person_id, email, hash) SELECT id, '{ADA}', {hash} FROM p WHERE {n} < 3"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&w.app.pool).await.unwrap();
    }
    let mut all = Vec::new();
    for n in 3..8 {
        set(&w, "DELETE FROM members.rate").await;
        let who: Uuid = sqlx::query_scalar("SELECT id FROM people.person WHERE first_name = $1").bind(format!("No{n}")).fetch_one(&w.app.pool).await.unwrap();
        let page = w.page(MINE).await;
        page.by_code(ADA).await;
        all.push(Visit::begin(&w, &page.post("/v1/oauth/person", &[("person", &who.to_string())]).await).await);
    }
    set(&w, "DELETE FROM members.rate").await;
    let fields = [("act", "password_set"), ("password", GOOD)];
    let set_it = |n: usize| all[n].act(&fields);
    tokio::join!(set_it(0), set_it(1), set_it(2), set_it(3), set_it(4));
    assert_eq!(w.count("SELECT count(*) FROM members.password").await, 4);
}

/// Never answers.
struct Silent;
impl OldSystem for Silent {
    fn who<'a>(&'a self, _: &'a str, _: &'a str, _: &'a [Uuid]) -> Later<'a, Option<Uuid>> {
        Box::pin(std::future::pending())
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_system_before_has_three_seconds_from_the_start(pool: PgPool) {
    let mut w = World::new(pool).await;
    w.old = Some(Arc::new(Silent));
    set(&w, "UPDATE members.setting SET password = 'alone'").await;
    let wrong = async |email: &str| {
        let page = w.open(&[]).await;
        page.post("/v1/oauth/email", &[("email", email)]).await;
        let began = std::time::Instant::now();
        assert_eq!(page.post("/v1/oauth/password", &[("password", "wrong")]).await.status, 200);
        began.elapsed().as_secs_f64()
    };
    wrong(ADA).await;
    let hashes = wrong(ADA).await;
    set(&w, "UPDATE members.setting SET old_password = true").await;
    let all = wrong(ADA).await;
    // What the hashes take is not on top of it.
    assert!(all < hashes.max(3.0) + hashes.min(3.0) / 2.0, "{all} with {hashes} for the hashes");
}
