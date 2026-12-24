//! Attacks on the way members sign in: proofs and tokens that are copied, changed, late or somebody else's.
#![allow(clippy::unwrap_used)]

mod common;

use aws_lc_rs::signature::KeyPair;
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD as B64};
use common::members::{BACK, Device, HOME, Page, World, text, there_is_no_sign_in};
use common::with_key;
use harbor::app::Job;
use harbor::developer::oauth::Refused;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

const LIVE: &str = "SELECT count(*) FROM members.live_sign_in";

// ------------------------------------------------------------- tied to a key

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_copied_token_is_of_no_use_without_the_key(pool: PgPool) {
    let w = World::new(pool).await;
    let (mine, thief) = (Device::new(), Device::new());
    let tokens = w.sign_in("ada@example.com", Some(&mine)).await;
    assert_eq!(tokens["token_type"], "DPoP");
    let access = text(&tokens, "access_token");
    let good = mine.for_token("GET", "/v1/me", access);
    let r = w.me("DPoP", &tokens, Some(&good)).await;
    assert_eq!((r.status, r.body["first_name"].as_str()), (200, Some("Ada")), "{}", r.text);
    // The same proof again, which somebody on the way could have kept.
    assert_eq!(w.me("DPoP", &tokens, Some(&good)).await.error(), "invalid_dpop_proof");
    for (scheme, proof) in [
        ("Bearer", None),
        ("Bearer", Some(mine.for_token("GET", "/v1/me", access))),
        ("DPoP", None),
        ("DPoP", Some(thief.for_token("GET", "/v1/me", access))),
        ("DPoP", Some(mine.for_token("GET", "/v1/me", "another token"))),
        ("DPoP", Some(mine.proof("GET", "/v1/me", json!({})))),
        ("DPoP", Some(mine.for_token("POST", "/v1/me", access))),
        ("DPoP", Some(mine.for_token("GET", "/v1/me/sessions", access))),
        ("Basic", None),
    ] {
        let r = w.me(scheme, &tokens, proof.as_deref()).await;
        assert_eq!(r.status, 401, "{scheme} {proof:?}");
        assert!(r.headers["www-authenticate"].to_str().unwrap().starts_with("DPoP algs=\"ES256\""), "{:?}", r.headers);
    }
    // Trying does not sign the member out, and a tie cannot be added to a token that has none.
    assert_eq!(w.count(LIVE).await, 1);
    let loose = w.sign_in("ada@example.com", None).await;
    let proof = mine.for_token("GET", "/v1/me", text(&loose, "access_token"));
    assert_eq!((w.me("DPoP", &loose, Some(&proof)).await.status, w.me("Bearer", &loose, None).await.status), (401, 200));
    let point: Vec<u8> = sqlx::query_scalar("SELECT key_point FROM members.live_sign_in WHERE key_point IS NOT NULL").fetch_one(&w.app.pool).await.unwrap();
    assert_eq!(point, mine.pair.public_key().as_ref());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_proof_that_was_made_up_is_refused(pool: PgPool) {
    let w = World::new(pool).await;
    let device = Device::new();
    let tokens = w.sign_in("ada@example.com", Some(&device)).await;
    let ath = B64.encode(Sha256::digest(text(&tokens, "access_token")));
    let now = chrono::Utc::now().timestamp();
    let claims = |with: Value| {
        let mut all = json!({ "jti": Uuid::new_v4(), "htm": "GET", "htu": format!("{HOME}/v1/me"), "iat": now, "ath": ath });
        all.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        all
    };
    let head = |with: Value| {
        let mut all = json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": device.jwk() });
        all.as_object_mut().unwrap().extend(with.as_object().unwrap().clone());
        all
    };
    let unsigned = |head: Value| format!("{}.{}.", B64.encode(head.to_string()), B64.encode(claims(json!({})).to_string()));
    // The public key used as if it were a shared secret.
    let confused = {
        let text = format!("{}.{}", B64.encode(head(json!({ "alg": "HS256" })).to_string()), B64.encode(claims(json!({})).to_string()));
        let mark = aws_lc_rs::hmac::sign(&aws_lc_rs::hmac::Key::new(aws_lc_rs::hmac::HMAC_SHA256, device.pair.public_key().as_ref()), text.as_bytes());
        format!("{text}.{}", B64.encode(mark))
    };
    let good = device.sign(&head(json!({})), &claims(json!({})));
    let mut changed: Vec<String> = good.split('.').map(Into::into).collect();
    changed[1] = B64.encode(claims(json!({ "jti": "another-one" })).to_string());
    let mut private = device.jwk();
    private["d"] = json!("AAAA");
    let long = format!("{}=", device.half(0));
    for (what, proof, error) in [
        ("none", unsigned(head(json!({ "alg": "none" }))), "invalid_dpop_proof"),
        ("no signature", unsigned(head(json!({}))), "invalid_dpop_proof"),
        ("a shared secret", confused, "invalid_dpop_proof"),
        ("changed claims", changed.join("."), "invalid_dpop_proof"),
        ("another algorithm", device.sign(&head(json!({ "alg": "RS256" })), &claims(json!({}))), "invalid_dpop_proof"),
        ("another kind of token", device.sign(&head(json!({ "typ": "JWT" })), &claims(json!({}))), "invalid_dpop_proof"),
        ("another key named", device.sign(&head(json!({ "jwk": Device::new().jwk() })), &claims(json!({}))), "invalid_dpop_proof"),
        ("the private key", device.sign(&head(json!({ "jwk": private })), &claims(json!({}))), "invalid_dpop_proof"),
        (
            "the key written another way",
            device.sign(&head(json!({ "jwk": { "kty": "EC", "crv": "P-256", "x": long, "y": device.half(1) } })), &claims(json!({}))),
            "invalid_dpop_proof",
        ),
        ("a demand we do not know", device.sign(&head(json!({ "crit": ["x"] })), &claims(json!({}))), "invalid_dpop_proof"),
        ("another host", device.sign(&head(json!({})), &claims(json!({ "htu": "https://evil.example.com/v1/me" }))), "invalid_dpop_proof"),
        ("a short id", device.sign(&head(json!({})), &claims(json!({ "jti": "x" }))), "invalid_dpop_proof"),
        ("long ago", device.sign(&head(json!({})), &claims(json!({ "iat": now - 120 }))), "use_dpop_nonce"),
        ("made ahead", device.sign(&head(json!({})), &claims(json!({ "iat": now + 120 }))), "use_dpop_nonce"),
        ("a made up nonce", device.sign(&head(json!({})), &claims(json!({ "nonce": "AAAAAAAAAAAAAAAA" }))), "use_dpop_nonce"),
        ("nothing", "x".into(), "invalid_dpop_proof"),
    ] {
        let r = w.me("DPoP", &tokens, Some(&proof)).await;
        assert_eq!((r.status, r.error()), (401, error), "{what}: {}", r.text);
        assert!(r.headers["www-authenticate"].to_str().unwrap().contains(error), "{what}");
    }
    // A clock that is wrong is no trouble with a value of ours, and two proofs are not one.
    let nonce = w.nonce(&device).await;
    let late = device.sign(&head(json!({})), &claims(json!({ "iat": now - 86_400, "nonce": nonce })));
    assert_eq!(w.me("DPoP", &tokens, Some(&late)).await.status, 200);
    let sent = format!("DPoP {}", text(&tokens, "access_token"));
    let (a, b) = (device.sign(&head(json!({})), &claims(json!({}))), device.sign(&head(json!({})), &claims(json!({}))));
    assert_eq!(w.call("GET", "/v1/me", &[("authorization", &sent), ("dpop", &a), ("dpop", &b)], None).await.status, 401);
    // Without its own address Harbor cannot say what a proof is for, so it takes none.
    w.run("UPDATE members.setting SET address = NULL").await;
    assert_eq!(w.me("DPoP", &tokens, Some(&good)).await.error(), "address_needed");
    let asked = w.call("GET", &w.way_in(&[("dpop_jkt", &device.print())]), &[], None).await.answer();
    assert_eq!((asked["error"].as_str(), asked["state"].as_str()), ("address_needed", "st&1"), "before the member has typed anything");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refresh_token_needs_its_key_and_a_new_proof(pool: PgPool) {
    let w = World::new(pool).await;
    let (mine, thief) = (Device::new(), Device::new());
    let first = w.sign_in("ada@example.com", Some(&mine)).await;
    assert_eq!(w.refresh(&[], &first).await.error(), "invalid_dpop_proof");
    assert_eq!(w.refresh(&[("dpop", &w.fresh(&thief).await)], &first).await.error(), "invalid_dpop_proof");
    let old = w.refresh(&[("dpop", &mine.proof("POST", "/v1/oauth/token", json!({})))], &first).await;
    assert_eq!((old.status, old.error()), (400, "use_dpop_nonce"));
    // None of that used it up.
    let second = w.refresh(&[("dpop", &w.fresh(&mine).await)], &first).await;
    assert_eq!((second.status, second.body["token_type"].as_str()), (200, Some("DPoP")), "{}", second.text);

    // The answer was lost. However late, the same phone gets another one, and the lost one no longer works.
    w.run("UPDATE members.token SET used_at = now() - interval '2 days' WHERE used_at IS NOT NULL").await;
    let third = w.refresh(&[("dpop", &w.fresh(&mine).await)], &first).await;
    assert_eq!(third.status, 200, "{}", third.text);
    let proof = mine.for_token("GET", "/v1/me", text(&second.body, "access_token"));
    assert_eq!(w.me("DPoP", &second.body, Some(&proof)).await.status, 401);
    // Once the new one was used, the old one is reuse.
    assert_eq!(w.refresh(&[("dpop", &w.fresh(&mine).await)], &third.body).await.status, 200);
    assert_eq!(w.refresh(&[("dpop", &w.fresh(&mine).await)], &first).await.error(), "invalid_grant");
    assert_eq!(w.count(LIVE).await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_lost_answer_does_not_sign_anybody_out(pool: PgPool) {
    let w = World::new(pool).await;
    let first = w.sign_in("ada@example.com", None).await;
    let lost = w.refresh(&[], &first).await.body;
    let kept = w.refresh(&[], &first).await;
    assert_eq!(kept.status, 200, "{}", kept.text);
    // Whoever has the lost one is somebody else, so both are out.
    assert_eq!(w.refresh(&[], &lost).await.status, 400);
    assert_eq!((w.me("Bearer", &kept.body, None).await.status, w.count(LIVE).await), (401, 0));

    // Without a key only for a minute, and never after the new one was used.
    let first = w.sign_in("ada@example.com", None).await;
    w.refresh(&[], &first).await;
    w.run("UPDATE members.token SET used_at = now() - interval '61 seconds' WHERE used_at IS NOT NULL").await;
    assert_eq!((w.refresh(&[], &first).await.status, w.count(LIVE).await), (400, 0));
    let first = w.sign_in("ada@example.com", None).await;
    let second = w.refresh(&[], &first).await.body;
    assert_eq!(w.refresh(&[], &second).await.status, 200);
    assert_eq!((w.refresh(&[], &first).await.status, w.count(LIVE).await), (400, 0));

    // Ten at once: whatever order they come in, one pair of tokens works in the end.
    let first = w.sign_in("ada@example.com", None).await;
    let all = futures_util::future::join_all((0..10).map(|_| w.refresh(&[], &first))).await;
    let good: Vec<_> = all.iter().filter(|r| r.status == 200).collect();
    let mut working = 0;
    for r in &good {
        working += usize::from(w.me("Bearer", &r.body, None).await.status == 200);
    }
    assert_eq!((good.len(), working), (10, 1));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_can_be_tied_to_a_key_before_it_is_made(pool: PgPool) {
    let w = World::new(pool).await;
    let (mine, thief) = (Device::new(), Device::new());
    for (device, status) in [(Some(&thief), 400), (None, 400), (Some(&mine), 200)] {
        let code = w.code("ada@example.com", &[("dpop_jkt", &mine.print())]).await["code"].clone();
        let proof = device.map(|d| d.proof("POST", "/v1/oauth/token", json!({})));
        let headers: Vec<_> = proof.iter().map(|p| ("dpop", p.as_str())).collect();
        assert_eq!(w.trade(&headers, &code).await.status, status);
    }
    // An app that asks for a key gets no tokens without one, and those it had stop.
    let loose = w.sign_in("ada@example.com", None).await;
    let staff = w.staff().await;
    let path = format!("/v1/apps/{}/proof", w.id);
    let version = staff.get(&path).await.body["version"].as_i64();
    assert_eq!(staff.send("PUT", &path, version, Some(json!({ "needs_key": true }))).await.status, 200);
    assert_eq!(w.me("Bearer", &loose, None).await.status, 401);
    let code = w.code("ada@example.com", &[]).await["code"].clone();
    assert_eq!(w.trade(&[], &code).await.error(), "invalid_dpop_proof");
    assert_eq!(w.trade(&[("dpop", &mine.proof("POST", "/v1/oauth/token", json!({})))], &code).await.status, 200);
}

// ------------------------------------------------------------- the app itself

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_app_with_a_secret_is_nobody_without_it(pool: PgPool) {
    let w = World::new(pool).await;
    let staff = w.staff().await;
    let path = format!("/v1/apps/{}/secret", w.id);
    let first = staff.post(&path, json!({})).await.body["secret"].as_str().unwrap().to_string();
    let basic = |id: &str, secret: &str| format!("Basic {}", BASE64_STANDARD.encode(format!("{id}:{secret}")));
    let good = basic(&w.key, &first);
    let code = w.code("ada@example.com", &[]).await["code"].clone();
    assert_eq!((w.trade(&[], &code).await.status, w.trade(&[("authorization", &basic(&w.key, "hbc_x"))], &code).await.status), (401, 401));
    let tokens = w.trade(&[("authorization", &good)], &code).await;
    assert_eq!(tokens.status, 200, "{}", tokens.text);
    let refresh = [("grant_type", "refresh_token"), ("refresh_token", text(&tokens.body, "refresh_token"))];
    assert_eq!(w.token(&[], &refresh).await.error(), "invalid_client");
    assert_eq!(w.call("POST", "/v1/oauth/revoke", &[], Some(&[("client_id", &w.key), ("token", refresh[1].1)])).await.status, 401);
    // Another app's secret is no good, even with this app's name.
    let (other, key) = w.site("Other").await;
    let theirs = staff.post(&format!("/v1/apps/{other}/secret"), json!({})).await.body["secret"].as_str().unwrap().to_string();
    for header in [basic(&w.key, &theirs), basic(&key, &theirs), "Basic !".into(), basic("", "")] {
        assert_eq!(w.token(&[("authorization", &header)], &refresh).await.status, 401, "{header}");
    }
    // A new secret, and the old one for a day.
    let second = staff.post(&path, json!({})).await.body["secret"].as_str().unwrap().to_string();
    let next = w.token(&[("authorization", &good)], &refresh).await;
    assert_eq!(next.status, 200);
    w.run("UPDATE members.app SET old_secret_until = now()").await;
    let refresh = [("grant_type", "refresh_token"), ("refresh_token", text(&next.body, "refresh_token"))];
    assert_eq!(w.token(&[("authorization", &good)], &refresh).await.status, 401);
    let mut in_form = refresh.to_vec();
    in_form.push(("client_secret", &second));
    assert_eq!(w.token(&[("authorization", &basic(&w.key, &second))], &in_form).await.status, 400);
    assert_eq!(w.token(&[], &in_form).await.status, 200);
    assert_eq!(staff.post(&path, json!({ "stop_old": true })).await.body["old_secret_until"], Value::Null);
    assert_eq!(w.token(&[], &in_form).await.status, 401);
    // Harbor keeps neither, and says neither anywhere.
    for table in ["members.app", "platform.audit_log", "platform.request_key", "platform.outbox_event"] {
        let all: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT coalesce(string_agg(t::text, ' '), '') FROM {table} t")))
            .fetch_one(&w.app.pool)
            .await
            .unwrap();
        assert!(!all.contains("hbc_") && !all.contains(&second[4..]), "{table}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn harbor_says_who_it_is(pool: PgPool) {
    let w = World::new(pool).await;
    assert_eq!(w.code("ada@example.com", &[]).await["iss"], HOME);
    let about = w.call("GET", "/.well-known/oauth-authorization-server", &[], None).await;
    assert_eq!((about.status, about.body["issuer"].as_str(), about.body["code_challenge_methods_supported"].clone()), (200, Some(HOME), json!(["S256"])));
    // The name in the request is not believed.
    let lied = w.call("GET", "/.well-known/oauth-authorization-server", &[("host", "evil.example.com"), ("x-forwarded-host", "evil.example.com")], None).await;
    assert_eq!(lied.body, about.body);
    // A browser may only save the address it is on.
    let staff = w.staff().await;
    let at = staff.get("/v1/member-sign-in").await.body["version"].as_i64();
    for bad in ["http://harbor.example.com", "https://harbor.example.com/x", "harbor.example.com", "https://a@harbor.example.com", "javascript:alert(1)"] {
        assert_eq!(staff.send("PUT", "/v1/member-sign-in", at, Some(json!({ "address": bad }))).await.status, 422, "{bad}");
    }
    let cookie = format!("harbor={}", staff.token());
    let from = |origin: &str| {
        common::Client::new(&w.app)
            .with("cookie", &cookie)
            .with("x-harbor-request", "1")
            .with("if-match", &format!("\"{}\"", at.unwrap()))
            .with("origin", origin)
    };
    let body = json!({ "address": "https://club.example.com" });
    assert_eq!(from(HOME).send("PUT", "/v1/member-sign-in", Some(body.clone())).await.status, 422);
    assert_eq!(from("https://club.example.com").send("PUT", "/v1/member-sign-in", Some(body)).await.status, 200);
}

// ------------------------------------------------------ what needs more proof

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_needs_a_sign_in_from_a_moment_ago(pool: PgPool) {
    let w = World::new(pool).await;
    let ada = w.sign_in("ada@example.com", None).await;
    let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&w.app.pool).await.unwrap();
    let ask = async |token: &Value, path: &str, body: Value| {
        let client =
            common::Client::new(&w.app).with("authorization", &format!("Bearer {}", text(token, "access_token"))).with("idempotency-key", common::A_NEW_KEY);
        client.send("POST", path, Some(body)).await
    };
    let pay = json!({ "club_id": club, "purpose": "store_method", "return_url": BACK });
    let join = json!({ "plan_id": Uuid::now_v7(), "club_id": club, "return_url": BACK });
    let (joins, changes) = ("/v1/me/memberships", format!("/v1/me/memberships/{}/changes", Uuid::now_v7()));
    let change = json!({ "kind": "cancel", "last_day": "2030-01-01" });
    for (path, body) in [("/v1/me/payment-pages", &pay), (joins, &join)] {
        assert_ne!(ask(&ada, path, body.clone()).await.body["type"], "prove_again", "{path}");
    }
    w.run("UPDATE members.session SET proved_at = now() - interval '11 minutes'").await;
    // New tokens are not a new sign-in.
    let ada = w.refresh(&[], &ada).await.body;
    for (path, body) in [("/v1/me/payment-pages", &pay), (joins, &join), (&changes, &change)] {
        let r = ask(&ada, path, body.clone()).await;
        assert_eq!((r.status.as_u16(), r.body["type"].as_str()), (403, Some("prove_again")), "{path}: {}", r.body);
    }
    assert_eq!(w.me("Bearer", &ada, None).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_old_email_can_stop_a_new_one(pool: PgPool) {
    let w = World::new(pool).await;
    assert_eq!(w.count("SELECT count(*) FROM members.email_change").await, 0, "a first email is no change");
    // A second email is as good a way in as another one.
    let ada = w.sign_in("ada@example.com", None).await;
    w.run("INSERT INTO people.person_contact (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'email', 'New@example.com' FROM people.person WHERE first_name = 'Ada'").await;
    let sure = async |token: &Value| {
        let client =
            common::Client::new(&w.app).with("authorization", &format!("Bearer {}", text(token, "access_token"))).with("idempotency-key", common::A_NEW_KEY);
        let club: Uuid = sqlx::query_scalar("SELECT id FROM platform.club").fetch_one(&w.app.pool).await.unwrap();
        client.send("POST", "/v1/me/payment-pages", Some(json!({ "club_id": club, "purpose": "store_method", "return_url": BACK }))).await.body["type"].clone()
    };
    assert_eq!(sure(&ada).await, "email_unproven");
    w.app.publish().await;
    let id: Uuid = sqlx::query_scalar("SELECT id FROM members.email_change").fetch_one(&w.app.pool).await.unwrap();
    let mail = String::from_utf8(w.app.files.get(&format!("mail/{id}-0.txt")).await.unwrap().unwrap()).unwrap();
    assert!(mail.starts_with("To: ada@example.com") && !mail.to_lowercase().contains("new@example.com"), "{mail}");
    let token = mail.split("token=").nth(1).unwrap().trim().to_string();

    // Proven, and still open to an objection.
    let new = w.sign_in("new@example.com", None).await;
    assert_ne!(sure(&new).await, "email_unproven");
    let staff = w.staff().await;
    assert_eq!(staff.get("/v1/email-changes").await.body, json!([]));
    // Looking at the link does nothing.
    let page = w.call("GET", &format!("/v1/oauth/not-me?token={token}"), &[], None).await;
    assert!(page.status == 200 && page.text.contains("It was not me"));
    assert_eq!(w.me("Bearer", &new, None).await.status, 200);
    assert_eq!(w.call("POST", "/v1/oauth/not-me", &[], Some(&[("token", "x")])).await.status, 400);
    assert_eq!(w.call("POST", "/v1/oauth/not-me", &[], Some(&[("token", &token)])).await.status, 200);
    assert_eq!(w.call("POST", "/v1/oauth/not-me", &[], Some(&[("token", &token)])).await.status, 400);
    for one in [&ada, &new] {
        assert_eq!((w.me("Bearer", one, None).await.status, w.refresh(&[], one).await.status), (401, 400));
    }
    assert_eq!(w.count(LIVE).await, 0);
    let listed = staff.get("/v1/email-changes").await.body;
    assert_eq!((listed[0]["name"].as_str(), listed[0]["objected_at"].is_string()), (Some("Ada Moss"), true));
    // A key may read the record and still not let anybody back in.
    let key = with_key(&w.app, &["audit.read", "people.write"]).await;
    let settle = format!("/v1/email-changes/{id}/settle");
    assert_eq!(key.send("POST", &settle, Some(json!({ "how": "x" }))).await.status, 403);
    assert_eq!(staff.post(&settle, json!({ "how": " " })).await.status, 422);
    // The email they did not want is still the way in, so that is put right first, or said to be right.
    let r = staff.post(&settle, json!({ "how": "Came with a passport" })).await;
    assert_eq!((r.status.as_u16(), r.body["type"].as_str(), listed[0]["still_there"].as_bool()), (409, Some("still_there"), Some(true)), "{}", r.body);
    assert_eq!(staff.post(&settle, json!({ "how": "Came with a passport", "theirs": true })).await.status, 204);
    // Whoever was in before may be who it was about, so they are not in again.
    assert_eq!(w.count(LIVE).await, 0);
    for one in [&ada, &new] {
        assert_eq!((w.me("Bearer", one, None).await.status, w.refresh(&[], one).await.status), (401, 400));
    }
    w.sign_in("new@example.com", None).await;

    // Twice within a week is on the list by itself.
    w.run("UPDATE people.person_contact SET value = 'third@example.com' WHERE value = 'New@example.com'").await;
    assert_eq!(w.count(LIVE).await, 0);
    let listed = staff.get("/v1/email-changes").await.body;
    assert_eq!((listed.as_array().unwrap().len(), listed[0]["changes"].as_i64(), listed[0]["email"].as_str()), (1, Some(2), Some("third@example.com")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whatever_ends_a_sign_in_ends_what_stands_on_it(pool: PgPool) {
    let w = World::new(pool).await;
    for sql in [
        "UPDATE people.person SET status = 'closed' WHERE first_name = 'Ada'",
        "UPDATE people.person_contact SET ended_at = now(), is_primary = false WHERE value = 'ada@example.com'",
        "INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) SELECT gen_random_uuid(), id, '{sign_in}', 'x', platform.today(NULL), '{}' FROM people.person WHERE first_name = 'Ada'",
        "UPDATE members.app SET ended_at = now()",
        "UPDATE members.session SET idle_until = now()",
        "SELECT members.end_sessions(id, 'by_staff') FROM people.person WHERE first_name = 'Ada'",
    ] {
        w.sign_in("ada@example.com", Some(&Device::new())).await;
        let mut tx = w.app.pool.begin().await.unwrap();
        let live = async |tx: &mut sqlx::PgConnection| sqlx::query_scalar::<_, i64>(LIVE).fetch_one(tx).await.unwrap();
        assert!(live(&mut tx).await > 0);
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        assert_eq!(live(&mut tx).await, 0, "{sql}");
        tx.rollback().await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_log_says_who_came_in_who_was_refused_and_who_left(pool: PgPool) {
    let w = World::new(pool).await;
    let log = async |action: &'static str| -> Vec<(Value, Value)> {
        sqlx::query_as(
            "SELECT actor, after FROM platform.audit_log WHERE action = $1 AND person_id = (SELECT id FROM people.person WHERE first_name = 'Ada') ORDER BY id",
        )
        .bind(action)
        .fetch_all(&w.app.pool)
        .await
        .unwrap()
    };
    let page = w.open(&[]).await;
    page.post("/v1/oauth/email", &[("email", "ada@example.com")]).await;
    let code = page.mailed().await.unwrap();
    let wrong = if code == "00000000" { "00000001" } else { "00000000" };
    let id: Uuid = page.attempt.parse().unwrap();
    // Asked for by a form that was sent before any code was tried, and then once for every wrong one.
    crate::common::program(&w.app).await.run(Job::MemberRefused(id, Refused::Code), None).await.unwrap();
    assert_eq!(log("member.sign_in_refused").await, vec![]);
    for _ in 0..2 {
        assert_eq!(page.post("/v1/oauth/code", &[("code", wrong)]).await.status, 200);
        crate::common::program(&w.app).await.run(Job::MemberRefused(id, Refused::Code), None).await.unwrap();
    }
    let refused = json!({ "app": "Tidewater website", "reason": "the code was wrong", "with_id": w.id });
    assert_eq!(log("member.sign_in_refused").await, vec![(json!({ "kind": "harbor", "name": "Sign-in" }), refused)]);

    // An email nobody has leaves no trace.
    let nobody = w.open(&[]).await;
    nobody.post("/v1/oauth/email", &[("email", "nobody@example.com")]).await;
    nobody.post("/v1/oauth/code", &[("code", wrong)]).await;
    let before = w.count("SELECT count(*) FROM platform.audit_log").await;
    crate::common::program(&w.app).await.run(Job::MemberRefused(nobody.attempt.parse().unwrap(), Refused::Password), None).await.unwrap();
    assert_eq!(w.count("SELECT count(*) FROM platform.audit_log").await, before);

    let tokens = w.sign_in("ada@example.com", None).await;
    let (actor, after) = log("member.signed_in").await.pop().unwrap();
    assert_eq!((&actor["kind"], &actor["name"], &actor["app_id"]), (&json!("member"), &json!("Ada Moss"), &json!(w.id)));
    assert_eq!((&after["app"], &after["ways"], &after["with_id"]), (&json!("Tidewater website"), &json!(["email"]), &json!(w.id)));
    let revoke = [("client_id", w.key.as_str()), ("token", text(&tokens, "refresh_token"))];
    for _ in 0..2 {
        assert_eq!(w.call("POST", "/v1/oauth/revoke", &[], Some(&revoke)).await.status, 200);
    }
    let out = log("member.signed_out").await;
    assert_eq!((out.len(), &out[0].0["kind"], &out[0].1["with_id"]), (1, &json!("member"), &json!(w.id)));

    // Whoever is blocked gets no code, and staff see that they tried.
    w.run("INSERT INTO people.block (id, person_id, scope, reason, starts_on, made_by) SELECT gen_random_uuid(), id, '{sign_in}', 'x', platform.today(NULL), '{}' FROM people.person WHERE first_name = 'Ada'").await;
    let kept = w.open(&[]).await;
    kept.post("/v1/oauth/email", &[("email", "ada@example.com")]).await;
    assert_eq!(kept.mailed().await, None);
    assert_eq!(log("member.sign_in_refused").await.pop().unwrap().1["reason"], json!("they are kept from signing in"));

    // Nothing that lets anybody in is in the log.
    let all: String = sqlx::query_scalar("SELECT string_agg(l::text, ' ') FROM platform.audit_log l").fetch_one(&w.app.pool).await.unwrap();
    for hidden in [code.as_str(), text(&tokens, "access_token"), text(&tokens, "refresh_token")] {
        assert!(!all.contains(hidden), "{hidden}");
    }
}

// ------------------------------------------------------ the switch, and ways that cannot work

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_cannot_sign_in_until_somebody_switches_it_on(pool: PgPool) {
    let app = common::app(pool);
    there_is_no_sign_in(&app, &[]).await;
    let staff = common::Browser::staff(&app, "ivy@example.com", &[]).await;
    let switch = async |on: Value| {
        let now = staff.get("/v1/member-sign-in").await.body;
        let r = staff.send("PUT", "/v1/member-sign-in", now["version"].as_i64(), Some(json!({ "address": HOME, "on": on }))).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body["on"].clone()
    };
    // An app and an address are not enough, and neither is a key that may do everything.
    let site = json!({ "name": "Tidewater website", "origins": ["https://www.example.com"], "redirects": [BACK], "scopes": ["profile"] });
    let key = staff.post("/v1/apps", site).await.body["key"].as_str().unwrap().to_string();
    assert_eq!(switch(Value::Null).await, false);
    let by_key = with_key(&app, harbor::auth::PERMISSIONS).await.with("if-match", "\"2\"").with("idempotency-key", "on");
    assert_eq!(by_key.send("PUT", "/v1/member-sign-in", Some(json!({ "address": HOME, "on": true }))).await.status, 403);
    let from_the_site = [("x-harbor-key", key.as_str()), ("origin", "https://www.example.com")];
    there_is_no_sign_in(&app, &from_the_site).await;

    assert_eq!(switch(json!(true)).await, true);
    let anybody = common::Client::new(&app);
    assert_eq!(anybody.get("/v1/me").await.status, 401);
    assert_eq!(anybody.get("/v1/oauth/authorize").await.status, 400);
    assert_eq!(switch(Value::Null).await, true, "what is left out stays");
    assert_eq!(switch(json!(false)).await, false);
    there_is_no_sign_in(&app, &from_the_site).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn switching_it_off_stops_who_is_signed_in_and_who_is_on_the_way(pool: PgPool) {
    let w = World::new(pool).await;
    let tokens = w.sign_in("ada@example.com", None).await;
    let bearer = format!("Bearer {}", text(&tokens, "access_token"));
    let page = w.open(&[]).await;
    assert_eq!(page.post("/v1/oauth/email", &[("email", "ada@example.com"), ("by", "code")]).await.status, 200);
    w.run("UPDATE members.setting SET open = false").await;
    there_is_no_sign_in(&w.app, &[("authorization", &bearer), ("cookie", &page.cookie), ("origin", "https://www.example.com")]).await;
    assert_eq!(page.mailed().await, None);
    w.run("UPDATE members.setting SET open = true").await;
    assert_eq!(w.me("Bearer", &tokens, None).await.status, 200);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_is_not_offered_where_harbor_cannot_send_one(pool: PgPool) {
    let mut w = World::new(pool).await;
    assert_eq!(w.staff().await.get("/v1/member-sign-in").await.body["sends_codes"], true);
    // A store that is no folder on this machine, as on a server.
    w.app.files = harbor::files::Files::Within { files: Box::new(w.app.files.clone()), place: "x".into(), kinds: &["imports", "jobs"] };
    let staff = w.staff().await;
    let now = staff.get("/v1/member-sign-in").await.body;
    assert_eq!((&now["sends_codes"], &now["passkeys"]), (&json!(false), &json!(true)));
    let ask = json!({ "address": HOME, "password": "with_code" });
    let r = staff.send("PUT", "/v1/member-sign-in", now["version"].as_i64(), Some(ask)).await;
    assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("password")), "{}", r.body);

    // Nobody has another way yet, so nothing is offered, and members are not told why.
    let first = w.call("GET", &w.way_in(&[]), &[], None).await;
    let cookie = first.headers["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
    let attempt: Uuid = sqlx::query_scalar("SELECT id FROM members.attempt").fetch_one(&w.app.pool).await.unwrap();
    let page = Page { w: &w, cookie, attempt: attempt.to_string(), first };
    assert!(page.first.text.contains("You cannot sign in here right now."), "{}", page.first.text);
    let forced = page.post("/v1/oauth/email", &[("email", "ada@example.com"), ("by", "code")]).await;
    for shown in [&page.first.text, &forced.text] {
        for word in ["name=\"email\"", "passkey", "code"] {
            assert!(!shown.contains(word), "{word}: {shown}");
        }
    }
    assert_eq!(w.count("SELECT count(*) FROM members.attempt WHERE email IS NOT NULL").await, 0);

    // A password somebody has already still works, and leads to no code.
    w.run("UPDATE members.setting SET password = 'alone'").await;
    sqlx::query("INSERT INTO members.password (person_id, email, hash) SELECT id, 'ada@example.com', $1 FROM people.person ORDER BY created_at LIMIT 1")
        .bind(harbor::developer::passwords::hash("a long good password").await.unwrap())
        .execute(&w.app.pool)
        .await
        .unwrap();
    let page = w.open(&[]).await;
    assert!(page.first.text.contains("name=\"email\"") && !page.first.text.contains("Send me a code"), "{}", page.first.text);
    let asked = page.post("/v1/oauth/email", &[("email", "ada@example.com"), ("by", "code")]).await;
    let wrong = page.post("/v1/oauth/password", &[("password", "a long wrong password")]).await;
    for shown in [&asked.text, &wrong.text] {
        assert!(shown.contains("name=\"password\"") && !shown.contains("code"), "{shown}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_invented_clubs_come_with_sign_in_switched_on_once(pool: PgPool) {
    let app = common::app(pool);
    harbor::demo::fill(&app, 12, false).await.unwrap();
    assert!(harbor::developer::open::is_on(&app.pool).await.unwrap());
    sqlx::query("UPDATE members.setting SET open = false").execute(&app.pool).await.unwrap();
    harbor::developer::demo::add(&app.pool).await.unwrap();
    assert!(!harbor::developer::open::is_on(&app.pool).await.unwrap(), "somebody turned it off");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_demo_refuses_a_database_with_anything_else_and_leaves_sign_in_off(pool: PgPool) {
    let app = common::app(pool);
    let staff = common::Browser::staff(&app, "ivy@example.com", &[]).await;
    assert_eq!(staff.post("/v1/people", json!({ "first_name": "Ada", "last_name": "Moss" })).await.status, 201);
    assert!(harbor::demo::fill(&app, 12, false).await.is_err());
    assert!(harbor::developer::demo::add(&app.pool).await.is_err());
    assert!(!harbor::developer::open::is_on(&app.pool).await.unwrap());
    let left: (i64, i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM people.person), (SELECT count(*) FROM platform.club), (SELECT count(*) FROM members.app)")
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(left, (1, 0, 0));
    there_is_no_sign_in(&app, &[]).await;
}
