//! Whoever works at one club learns nothing about the payments of another, however they ask.
#![allow(clippy::unwrap_used)]

mod billing_help;
mod common;

use billing_help::{World, club, dispute, world};
use common::{Browser, Client, app, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const NOBODY: &str = "0190a000-0000-7000-8000-000000000000";

async fn find(w: &World, sql: &'static str) -> Uuid {
    sqlx::query_scalar(sql).bind(w.club).fetch_one(&w.pool).await.unwrap()
}

/// What a club has once it has moved: a card reader, a connection test, an open page to pay on, a
/// dispute, a notice that fits nobody, a payment the old system took beside Harbor, and a risk
/// somebody took on.
struct Has {
    provider: Uuid,
    test: Uuid,
    terminal: Uuid,
    disputed: Uuid,
    page: Uuid,
    old: Uuid,
    risk: Uuid,
}

async fn has(w: &World, name: &str) -> Has {
    w.billed().await;
    let provider = find(w, "SELECT id FROM billing.provider_account WHERE club_id = $1").await;
    w.done("POST", &format!("/v1/billing/provider-accounts/{provider}/test"), json!({})).await;
    let test = find(
        w,
        "SELECT q.id FROM billing.provider_ask q JOIN billing.provider_account v ON v.id = q.provider_account_id WHERE v.club_id = $1 AND q.what = 'works'",
    )
    .await;
    let terminal = Uuid::now_v7();
    sqlx::query("INSERT INTO billing.terminal (id, club_id, provider_account_id, device, name) VALUES ($1, $2, $3, $4, 'Front desk')")
        .bind(terminal)
        .bind(w.club)
        .bind(provider)
        .bind(format!("V400m-{name}"))
        .execute(&w.pool)
        .await
        .unwrap();
    let disputed = w.last(0).await.0;
    assert_eq!(w.notice(dispute(disputed, 12_900, "open"), "known").await, 200);
    assert_eq!(w.notice(dispute(Uuid::now_v7(), 700, "open"), "unknown").await, 200);
    let link = w.done("POST", &format!("/v1/billing/accounts/{}/pay-link", w.accounts[1]), json!({ "kind": "card" })).await;
    let secret = link["url"].as_str().unwrap().split_once('#').unwrap().1;
    let opened = Client::new(&w.app).send("POST", "/v1/method-links/open", Some(json!({ "secret": secret }))).await;
    assert!(opened.status.is_success(), "{}", opened.body);
    let page = find(w, "SELECT id FROM billing.payment WHERE club_id = $1 AND cause = 'link'").await;
    sqlx::query(
        "INSERT INTO platform.run_by (id, club_id, area, runner, charge_from) VALUES (gen_random_uuid(), $1, 'payments', 'here', now() - interval '1 hour')",
    )
    .bind(w.club)
    .execute(&w.pool)
    .await
    .unwrap();
    let (old, risk) = (Uuid::now_v7(), Uuid::now_v7());
    sqlx::query(
        "INSERT INTO billing.old_payment (id, account_id, paid_on, kind, cause, result, amount_minor, provider, payment_ref, heard_by, taken_at)
         VALUES ($1, $2, current_date, 'card', 'recurring', 'paid', 12900, 'demo', $3, 'notice', now())",
    )
    .bind(old)
    .bind(w.accounts[0])
    .bind(format!("old-{name}"))
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO billing.switch_exception (id, club_id, problem, note, accepted_by) VALUES ($1, $2, 'old_charges_unseen', 'We compare every day', '{}')",
    )
    .bind(risk)
    .bind(w.club)
    .execute(&w.pool)
    .await
    .unwrap();
    Has { provider, test, terminal, disputed, page, old, risk }
}

/// Somebody who may do everything with money at one club, and nothing at any other.
async fn keeper(w: &World) -> Browser {
    Browser::staff(&w.app, "ada@example.com", &[]).await;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Money', $1)")
        .bind(["billing.read", "billing.write", "billing.refund", "settings.manage"].map(String::from).to_vec())
        .execute(&w.pool)
        .await
        .unwrap();
    Browser::staff(&w.app, "grace@example.com", &[("Money", Some(vec![w.club]))]).await
}

/// All that could have changed at a club.
async fn all(w: &World) -> Vec<Option<String>> {
    sqlx::query_scalar(
        "SELECT t::text FROM (
           SELECT to_jsonb(p) - 'version' - 'updated_at' AS t, p.id FROM billing.payment p WHERE p.club_id = $1
           UNION ALL SELECT to_jsonb(f), f.id FROM billing.payment_failure f JOIN billing.account a ON a.id = f.account_id WHERE a.club_id = $1
           UNION ALL SELECT to_jsonb(d), d.id FROM billing.dispute d JOIN billing.payment p ON p.id = d.payment_id WHERE p.club_id = $1
           UNION ALL SELECT to_jsonb(o), o.id FROM billing.old_payment o JOIN billing.account a ON a.id = o.account_id WHERE a.club_id = $1
           UNION ALL SELECT to_jsonb(l), l.id FROM billing.method_link l JOIN billing.account a ON a.id = l.account_id WHERE a.club_id = $1
           UNION ALL SELECT to_jsonb(m), m.id FROM billing.payment_method m JOIN billing.account a ON a.id = m.account_id WHERE a.club_id = $1
           UNION ALL SELECT to_jsonb(e), e.id FROM billing.switch_exception e WHERE e.club_id = $1
           UNION ALL SELECT to_jsonb(n), n.id FROM billing.terminal n WHERE n.club_id = $1) x ORDER BY x.id",
    )
    .bind(w.club)
    .fetch_all(&w.pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn payments_notices_and_disputes_of_another_club_are_not_there(pool: PgPool) {
    let app = app(pool);
    let (here, there) = (world(app.clone(), &["good", "declined"]).await, club(app.clone(), "b", &["good", "declined"]).await);
    let (ours, theirs) = (has(&here, "a").await, has(&there, "b").await);
    let desk = keeper(&here).await;
    let why = || json!({ "reason": "x" });
    let before = all(&there).await;

    // Every record of the other club gets the very answer of an id that nothing has.
    let account = there.accounts[0];
    for (method, path, body, id) in [
        ("GET", "/v1/billing/provider-tests/{}", None, theirs.test),
        ("GET", "/v1/billing/accounts/{}/agreements", None, account),
        ("GET", "/v1/billing/accounts/{}/old-invoices", None, account),
        ("GET", "/v1/payments/{}", None, theirs.disputed),
        ("POST", "/v1/billing/provider-accounts/{}/test", Some(json!({})), theirs.provider),
        ("POST", "/v1/billing/accounts/{}/pay-link", Some(json!({ "kind": "card" })), account),
        ("POST", "/v1/billing/failures/{}", Some(json!({ "action": "allow", "reason": "x" })), theirs.disputed),
        ("POST", "/v1/payments/{}/found", Some(json!({ "provider_ref": "X1", "reason": "x" })), theirs.page),
        ("POST", "/v1/payments/{}/let-go", Some(json!({ "looked_there": true, "reason": "x" })), theirs.page),
        ("POST", "/v1/payments/{}/pretend", Some(json!({ "paid": true })), theirs.page),
        ("POST", "/v1/payments/{}/cancel", Some(json!({})), theirs.page),
        ("POST", "/v1/old-payments/{}/take-on", Some(json!({})), theirs.old),
        ("POST", "/v1/old-payments/{}/what-for", Some(json!({ "days": [], "reason": "x" })), theirs.old),
        ("POST", "/v1/switch-exceptions/{}/settle", Some(why()), theirs.risk),
        ("DELETE", "/v1/switch-exceptions/{}", None, theirs.risk),
        ("DELETE", "/v1/terminals/{}", None, theirs.terminal),
        ("POST", "/v1/terminals/{}/payments", Some(json!({ "account_id": here.accounts[0], "amount_minor": 100 })), theirs.terminal),
    ] {
        let ask = async |id: &str| desk.send(method, &path.replace("{}", id), Some(1), body.clone()).await;
        let (known, missing) = (ask(&id.to_string()).await, ask(NOBODY).await);
        assert_eq!((known.status.as_u16(), &known.body), (404, &missing.body), "{method} {path}");
    }
    // The same for a payer who is named at a reader of one's own club.
    let pay = async |id: &str| desk.post(&format!("/v1/terminals/{}/payments", ours.terminal), json!({ "account_id": id, "amount_minor": 100 })).await;
    let (known, missing) = (pay(&account.to_string()).await, pay(NOBODY).await);
    assert_eq!((known.status.as_u16(), &known.body), (404, &missing.body));

    // A club that is named is refused.
    for path in [
        "proving",
        "proving/methods",
        "proving/methods.csv",
        "moving/payments",
        "moving/ready",
        "moving/open",
        "moving/exceptions",
        "moving/pays-with",
        "moving/to-send.csv",
        "method-links",
        "terminals",
    ] {
        assert_eq!(desk.get(&format!("/v1/clubs/{}/{path}", there.club)).await.status, 403, "{path}");
    }
    for (path, body) in [
        ("proving", json!({ "action": "start" })),
        ("proving/fix", json!({ "fixes": [] })),
        ("moving/exceptions", json!({ "accept": [], "note": "x" })),
        ("method-links", json!({ "account_ids": [account], "kind": "card" })),
        ("terminals", json!({ "provider_account_id": theirs.provider, "device": "V400m-1", "name": "x" })),
    ] {
        assert_eq!(desk.post(&format!("/v1/clubs/{}/{path}", there.club), body).await.status, 403, "{path}");
    }

    // Lists hold what is ours, and nothing else also when the other club is asked for.
    for path in ["failures", "notices", "paid-there", "unseen"] {
        let list = desk.get(&format!("/v1/billing/{path}")).await.body;
        let clubs: Vec<&Value> = list.as_array().unwrap().iter().map(|r| &r["club_id"]).collect();
        assert!(!clubs.is_empty() && clubs.iter().all(|c| **c == json!(here.club)), "{path}: {list}");
        assert_eq!(desk.get(&format!("/v1/billing/{path}?club_id={}", there.club)).await.body, json!([]), "{path}");
    }
    for path in ["return-rates", "nobody-charges"] {
        let list = desk.get(&format!("/v1/billing/{path}")).await;
        assert!(list.status == 200 && !list.body.to_string().contains(&there.club.to_string()), "{path}: {}", list.body);
    }
    assert_eq!(all(&there).await, before, "nothing moved at the other club");

    // At their own club they can do it.
    assert_eq!(desk.get(&format!("/v1/billing/provider-tests/{}", ours.test)).await.status, 200);
    let done = desk.post(&format!("/v1/old-payments/{}/what-for", ours.old), json!({ "days": [], "reason": "A locker" })).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!(desk.get("/v1/billing/paid-there").await.body, json!([]));
    let done = desk.post(&format!("/v1/switch-exceptions/{}/settle", ours.risk), json!({ "reason": "It is off" })).await;
    assert_eq!(done.status, 200, "{}", done.body);
    assert_eq!(desk.send("DELETE", &format!("/v1/terminals/{}", ours.terminal), None, None).await.status, 204);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_could_charge_somebody_twice_needs_a_person_who_just_signed_in(pool: PgPool) {
    let w = world(app(pool), &["good", "declined"]).await;
    let ours = has(&w, "a").await;
    let desk = keeper(&w).await;
    let batch = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.import_batch (id, name, state, preview, started_by) VALUES ($1, 'x', 'ready', '[{\"file\": \"people\"}, {\"file\": \"payment_methods\"}]', '{}')")
        .bind(batch)
        .execute(&w.pool)
        .await
        .unwrap();
    let ada = with_person(&w.app, harbor::auth::PERMISSIONS).await.with("idempotency-key", "a person");
    let actions = [
        (format!("/v1/clubs/{}/moving/exceptions", w.club), json!({ "accept": [], "note": "x" })),
        (format!("/v1/clubs/{}/moving/stored-file?provider=adyen&save=true", w.club), json!({})),
        (format!("/v1/clubs/{}/proving/fix", w.club), json!({ "fixes": [] })),
        (format!("/v1/switch-exceptions/{}/settle", ours.risk), json!({ "reason": "x" })),
        (format!("/v1/old-payments/{}/what-for", ours.old), json!({ "days": [], "reason": "x" })),
        (format!("/v1/payments/{}/found", ours.page), json!({ "provider_ref": "X1", "reason": "x" })),
        (format!("/v1/payments/{}/let-go", ours.page), json!({ "looked_there": true, "reason": "x" })),
        (format!("/v1/billing/failures/{}", ours.disputed), json!({ "action": "allow", "reason": "x" })),
    ];
    let before = all(&w).await;
    let load = format!("/v1/imports/{batch}/load");
    let key = common::with_key(&w.app, harbor::auth::PERMISSIONS).await.with("idempotency-key", "a program");
    for (path, body) in actions.iter().map(|(p, b)| (p, b.clone())).chain([(&load, json!({}))]) {
        let r = key.send("POST", path, Some(body)).await;
        assert_eq!((r.status.as_u16(), r.body["type"] == "prove_again"), (403, false), "{path}: {}", r.body);
    }
    assert_eq!(all(&w).await, before, "a key decides nothing about money");
    sqlx::query("UPDATE platform.staff_session SET proved_at = now() - interval '11 minutes'").execute(&w.pool).await.unwrap();
    for (path, body) in &actions {
        let r = desk.post(path, body.clone()).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("prove_again")), "{path}");
    }
    assert_eq!(ada.send("POST", &load, Some(json!({}))).await.body["type"], "prove_again");
    assert_eq!(all(&w).await, before);
    let state: String = sqlx::query_scalar("SELECT state FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&w.pool).await.unwrap();
    assert_eq!(state, "ready");
    // Looking needs none, and with a fresh one nobody is asked again.
    assert_eq!(desk.get("/v1/billing/failures").await.status, 200);
    sqlx::query("UPDATE platform.staff_session SET proved_at = now()").execute(&w.pool).await.unwrap();
    for (path, body) in &actions {
        let r = desk.post(path, body.clone()).await;
        assert_ne!(r.body["type"], "prove_again", "{path}");
    }
}
