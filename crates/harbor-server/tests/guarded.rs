//! What must not be possible at the desk: reading a link meant for somebody else, signing without the
//! right to, more money back than came in, and losing a paper or a no when two records become one.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, email, id, member, person, place};
use common::{Client, Reply, with_key};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const HERE: &str = "https://harbor.example.com";

async fn waiver(p: &Place) {
    let t = p.template("waiver", "Waiver", "I, {{signer}}, agree for {{full_name}}.", json!([])).await;
    p.made("/v1/document-requirements", json!({ "template_id": t })).await;
}

async fn ask(p: &Place, who: Uuid, more: Value) -> Reply {
    let mut body = json!({ "address": HERE, "club_id": p.club });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    p.post(&format!("/v1/people/{who}/sign-links"), body).await
}

fn holder(p: &Place, url: &str) -> Client {
    Client::new(&p.app).with("x-harbor-link", url.split_once('#').unwrap().1)
}

/// A link made for this person and opened.
async fn opened(p: &Place, who: Uuid) -> Client {
    let r = ask(p, who, json!({})).await;
    assert_eq!(r.status, 201, "{}", r.body);
    holder(p, r.body["url"].as_str().unwrap())
}

async fn signs(phone: &Client, paper: &Value) -> Reply {
    let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "Ada Moss", "agreed": true, "may_sign": true });
    if phone.get("/v1/sign").await.status == 200 {
        agrees(phone).await;
    }
    phone.send("POST", "/v1/sign", Some(body)).await
}

/// The link in the newest message kept on this machine, as its reader sees it.
async fn letter(p: &Place) -> String {
    p.app.run(Job::Send, None).await.unwrap();
    let id: Uuid = p.one("SELECT id FROM messages.message WHERE person_id IS NOT NULL ORDER BY id DESC LIMIT 1").await;
    let kept: Value = serde_json::from_slice(&p.app.files.get(&format!("outbox/{id}.json")).await.unwrap().unwrap()).unwrap();
    let text = kept["email"]["text"].as_str().unwrap();
    text.split_whitespace().find(|w| w.contains("/sign#")).unwrap().to_string()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_to_sign_never_leaves_by_a_way_nobody_approved(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let db = &p.app.pool;
    waiver(&p).await;
    sqlx::query("INSERT INTO platform.staff_user (id, email, name) VALUES ($1, 'owner@example.com', 'Marta Quill')")
        .bind(Uuid::now_v7())
        .execute(db)
        .await
        .unwrap();
    // To write messages is not to decide where they go.
    let writer = with_key(&p.app, &["messages.send"]).await;
    let own = json!({ "name": "Mine", "kind": "webhook", "channel": "email", "url": "https://mail.invalid/mail" });
    assert_eq!(writer.send("POST", "/v1/message-adapters", Some(own.clone())).await.status, 403);
    let ways = writer.get("/v1/message-adapters").await.body;
    let outbox = format!("/v1/message-adapters/{}", id(&ways[0]));
    assert_eq!(writer.send("PUT", &outbox, Some(json!({ "switched_on": false }))).await.status, 403);

    // Someone who may is still not sent the links of others.
    let made = p.made("/v1/message-adapters", own).await;
    assert_eq!(p.if_match(1, "PUT", &outbox, json!({ "switched_on": false })).await.status, 200);
    let r = ask(&p, p.leo, json!({ "send": true })).await;
    assert_eq!(r.status, 409, "{}", r.body);
    let hook = format!("/v1/message-adapters/{}/links", made["adapter"]["id"].as_str().unwrap());
    assert_eq!(p.if_match(1, "PUT", &hook, json!({ "approved": true })).await.status, 403, "a key approves nothing");
    assert!(
        sqlx::query("UPDATE messages.adapter SET links_by = '{}' WHERE kind = 'webhook'").execute(db).await.is_err(),
        "nor does anybody for a program outside"
    );

    // Owners hear of both, by the way that was in use before, even when that is the one now off.
    p.app.run(Job::Send, None).await.unwrap();
    let told: Vec<(String, String, String)> =
        sqlx::query_as("SELECT m.address, m.state, a.kind FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id ORDER BY m.id")
            .fetch_all(db)
            .await
            .unwrap();
    assert_eq!(told, vec![("owner@example.com".into(), "sent".into(), "outbox".into()); 2]);

    // Approval taken back while a link waits: it does not go.
    assert_eq!(p.if_match(2, "PUT", &outbox, json!({ "switched_on": true })).await.status, 200);
    sqlx::query("UPDATE messages.adapter SET switched_on = false WHERE kind = 'webhook'").execute(db).await.unwrap();
    assert_eq!(ask(&p, p.leo, json!({ "send": true })).await.status, 201);
    sqlx::query("UPDATE messages.adapter SET links_by = NULL").execute(db).await.unwrap();
    p.app.run(Job::Send, None).await.unwrap();
    assert_eq!(p.one::<String>("SELECT state FROM messages.message WHERE person_id IS NOT NULL").await, "not_sent");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_says_how_its_link_was_handed_over(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    waiver(&p).await;
    // Sent: whoever made it never sees it.
    let sent = ask(&p, p.leo, json!({ "send": true })).await;
    assert_eq!((sent.status.as_u16(), &sent.body["url"], &sent.body["sent"]), (201, &Value::Null, &json!(true)));
    assert!(!sent.body.to_string().contains("/sign#"));
    let phone = holder(&p, &letter(&p).await);
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    for paper in papers.as_array().unwrap() {
        assert_eq!(signs(&phone, paper).await.status, 200);
    }
    let shown = async |who: Uuid| p.staff.get(&format!("/v1/people/{who}/papers?club_id={}", p.club)).await.body["documents"][0].clone();
    let doc = shown(p.leo).await;
    assert_eq!((&doc["signed_through"], &doc["link_by"], &doc["sent_to"]), (&json!("email"), &json!("test"), &json!("ada@example.com")));

    // Handed over: marked as such.
    let ben = person(&p.app.pool, p.club, "Ben", "1990-01-01").await;
    let phone = opened(&p, ben).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    assert_eq!(signs(&phone, &paper).await.status, 200);
    let doc = shown(ben).await;
    assert_eq!((&doc["signed_through"], &doc["link_by"], &doc["sent_to"]), (&json!("by_hand"), &json!("test"), &Value::Null));

    // A club that does not want that: by email or at the desk only.
    let rules = json!({ "club_id": p.club, "links_by_hand": false, "asks_code": false, "needs_proof": false, "version": 0 });
    let writer = with_key(&p.app, &["documents.write"]).await;
    assert_eq!(writer.send("PUT", "/v1/document-rules", Some(rules.clone())).await.status, 403);
    assert_eq!(p.staff.send("PUT", "/v1/document-rules", Some(rules.clone())).await.status, 200);
    assert_eq!(p.staff.send("PUT", "/v1/document-rules", Some(rules)).await.status, 412);
    let una = person(&p.app.pool, p.club, "Una", "1990-01-01").await;
    email(&p.app.pool, una, "una@example.com").await;
    assert_eq!(ask(&p, una, json!({})).await.status, 409);
    assert_eq!(ask(&p, una, json!({ "at_desk": true })).await.status, 201);
    assert_eq!(ask(&p, una, json!({ "send": true })).await.status, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_shows_nothing_once_the_right_is_over(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    let db = &p.app.pool;
    waiver(&p).await;
    let phone = opened(&p, p.leo).await;
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    let of = |who: Uuid| papers.as_array().unwrap().iter().find(|x| x["person_id"] == json!(who)).unwrap().clone();
    let signed = signs(&phone, &of(p.leo)).await;
    let copy = format!("/v1/sign/copies/{}", signed.body["papers"].as_array().unwrap().iter().find_map(|x| x["document_id"].as_str()).unwrap());
    assert_eq!(phone.get(&copy).await.status, 200);

    // The day passes on which the right ends. Nobody changed anything, and still the child is gone from the page.
    let day = "UPDATE people.relationship SET ends_on = CASE WHEN $1 THEN current_date - 5 END";
    sqlx::query("ALTER TABLE people.relationship DISABLE TRIGGER USER").execute(db).await.unwrap();
    sqlx::query(day).bind(true).execute(db).await.unwrap();
    let left = phone.get("/v1/sign").await.body;
    assert_eq!(left["papers"].as_array().unwrap().iter().map(|x| x["person"].clone()).collect::<Vec<_>>(), ["Ada Moss"]);
    assert!(!left.to_string().contains("Leo"));
    assert_eq!(phone.get(&copy).await.status, 404);
    sqlx::query(day).bind(false).execute(db).await.unwrap();
    sqlx::query("ALTER TABLE people.relationship ENABLE TRIGGER USER").execute(db).await.unwrap();

    // Once everything is signed the link closes soon.
    assert_eq!(signs(&phone, &of(p.ada)).await.status, 200);
    let left: i64 = p.one("SELECT extract(epoch FROM expires_at - now())::bigint FROM documents.sign_link").await;
    assert!((1..=1800).contains(&left), "{left}");

    // Somebody ends or changes the right: every open link that leans on it is over.
    let ben = person(db, p.club, "Ben", "2016-01-01").await;
    sqlx::query("INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) SELECT $1, $2, $3, code, ARRAY['sign_for'] FROM people.relationship_kind LIMIT 1")
        .bind(Uuid::now_v7())
        .bind(p.ada)
        .bind(ben)
        .execute(db)
        .await
        .unwrap();
    let phone = opened(&p, ben).await;
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    // Another right given beside it changes nothing for the link.
    sqlx::query("UPDATE people.relationship SET rights = '{sign_for,view}' WHERE to_person_id = $1").bind(ben).execute(db).await.unwrap();
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    sqlx::query("UPDATE people.relationship SET rights = '{view}' WHERE to_person_id = $1").bind(ben).execute(db).await.unwrap();
    assert_eq!(phone.get("/v1/sign").await.status, 401);

    // So does a link sent to a mailbox that is no longer theirs.
    let una = person(db, p.club, "Una", "1990-01-01").await;
    email(db, una, "una@example.com").await;
    assert_eq!(ask(&p, una, json!({ "send": true })).await.status, 201);
    let phone = holder(&p, &letter(&p).await);
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    sqlx::query("UPDATE people.person_contact SET ended_at = now() WHERE person_id = $1").bind(una).execute(db).await.unwrap();
    assert_eq!(phone.get("/v1/sign").await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_is_an_adult_until_it_is_known(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    waiver(&p).await;
    let una = person(db, p.club, "Una", "1990-01-01").await;
    sqlx::query("UPDATE people.person SET birth_date = NULL WHERE id = $1").bind(una).execute(db).await.unwrap();
    for body in [json!({}), json!({ "signer_person_id": una })] {
        let r = ask(&p, una, body).await;
        assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!("adult")), "{}", r.body);
    }
    let path = format!("/v1/people/{una}/adult");
    let say = async |adult: bool| p.staff.send("PUT", &path, Some(json!({ "adult": adult, "how": "Saw an identity card" }))).await.status.as_u16();
    assert_eq!(say(true).await, 200);
    let phone = opened(&p, una).await;
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    assert_eq!(say(false).await, 200);
    assert_eq!(phone.get("/v1/sign").await.status, 401);

    // Leo grew up. The old right to sign for Leo is over, and Leo signs.
    sqlx::query("UPDATE people.person SET birth_date = current_date - interval '18 years 1 day' WHERE id = $1").bind(p.leo).execute(db).await.unwrap();
    let r = ask(&p, p.leo, json!({ "signer_person_id": p.ada })).await;
    assert_eq!(r.body["papers"], json!(["Waiver for Ada Moss"]));
    assert_eq!(ask(&p, p.leo, json!({})).await.body["signer"], "Leo Moss");
}

async fn thing(p: &Place, price: i64) -> Uuid {
    id(&p
        .made("/v1/stock", json!({ "club_id": p.club, "name": "Racket", "barcodes": [], "price_minor": price, "tax_rate": 0, "counted": false, "on_hand": 0 }))
        .await)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_goes_back_the_way_it_came(pool: PgPool) {
    let p = place(pool).await;
    let racket = thing(&p, 1_000).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 50_000 })).await;
    let sold = async |n: i32, pay: Value| {
        let body = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": racket, "quantity": n, "unit_minor": 1_000 }], "payments": pay });
        p.made("/v1/desk/sales", body).await
    };
    let back = async |who: &Client, sale: &Value, pay: Value| {
        let body = json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": sale["lines"][0]["id"], "quantity": 1, "to_shelf": true }], "payments": pay });
        who.send("POST", &format!("/v1/desk/sales/{}/returns", id(sale)), Some(body)).await.status.as_u16()
    };
    let (clerk, chief) = (with_key(&p.app, &["desk.use"]).await, with_key(&p.app, &["desk.use", "billing.refund"]).await);
    let cash = || json!([{ "method": "cash", "amount_minor": 1_000 }]);
    let owed = || json!([{ "method": "on_account", "amount_minor": 1_000, "payer_id": p.ada }]);
    let check = json!([{ "method": "check", "amount_minor": 1_000, "reference": "1042" }]);

    for pay in [owed(), check] {
        let sale = sold(1, pay.clone()).await;
        assert_eq!(back(&clerk, &sale, cash()).await, 403, "nobody paid cash for this");
        assert_eq!(back(&clerk, &sale, pay).await, 201);
    }
    let sale = sold(1, owed()).await;
    assert_eq!(back(&chief, &sale, cash()).await, 201);

    // Paid half and half: no more of either than came in, over both returns together.
    let sale = sold(2, json!([{ "method": "cash", "amount_minor": 1_000 }, { "method": "on_account", "amount_minor": 1_000, "payer_id": p.ada }])).await;
    assert_eq!(back(&clerk, &sale, cash()).await, 201);
    let now = p.staff.get(&format!("/v1/desk/sales/{}", id(&sale))).await.body;
    assert_eq!(now["payments"].as_array().unwrap().iter().map(|x| x["left_minor"].clone()).collect::<Vec<_>>(), [json!(0), json!(1_000)]);
    assert_eq!(back(&clerk, &sale, cash()).await, 403);
    // The club stopped taking it since. What came in that way still goes back that way.
    p.staff.send("PUT", "/v1/desk/pay-methods", Some(json!({ "club_id": p.club, "methods": ["cash"] }))).await;
    assert_eq!(back(&clerk, &sale, owed()).await, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_is_shown_once_is_not_kept_for_a_repeat(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p).await;
    let once = async |key: &str, path: &str, body: Value, version: Option<i32>| {
        let mut c = Client::new(&p.app).with("idempotency-key", key);
        c.headers.extend(p.staff.headers.clone());
        if let Some(v) = version {
            c = c.with("if-match", &format!("\"{v}\""));
        }
        (c.send("POST", path, Some(body.clone())).await, c.send("POST", path, Some(body)).await)
    };
    let hook = once("a", "/v1/webhooks", json!({ "name": "Books", "url": "https://example.com/hook" }), None).await;
    let rotate = format!("/v1/webhooks/{}/secret", hook.0.body["endpoint"]["id"].as_str().unwrap());
    let machine = once("b", "/v1/access/machines", json!({ "point_id": p.desk, "club_id": p.club, "name": "Left", "kind": "desk" }), None).await;
    let code = format!("/v1/access/machines/{}/code", machine.0.body["machine_id"].as_str().unwrap());
    let texts = json!({ "name": "Texts", "kind": "webhook", "channel": "sms", "url": "https://example.com/sms" });
    let all = [
        ("secret", hook),
        ("secret", once("c", &rotate, json!({}), Some(1)).await),
        ("secret", once("d", "/v1/message-adapters", texts, None).await),
        ("url", once("e", &format!("/v1/people/{}/sign-links", p.leo), json!({ "address": HERE }), None).await),
        ("code", machine),
        ("code", once("f", &code, json!({}), None).await),
    ];
    let kept: String = p.one("SELECT string_agg(response::text, ' ') FROM platform.request_key").await;
    for (field, (made, again)) in all {
        assert!(made.status.is_success(), "{}", made.body);
        let secret = made.body[field].as_str().unwrap();
        assert!(secret.len() > 10 && !kept.contains(secret), "{field} is kept");
        assert_eq!((again.status, &again.body[field], &again.body["shown_before"]), (made.status, &Value::Null, &json!(true)));
        assert_eq!(made.body["shown_before"], json!(false));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_and_a_no_follow_somebody_who_had_two_records(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    waiver(&p).await;
    let twice = person(db, p.club, "Ada", "1985-02-03").await;
    member(db, twice, &[twice], p.club, p.plan, "active").await;
    // Both have an account and a photo, which can be there once.
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    sqlx::query(
        "INSERT INTO people.person_photo (person_id, content_type, object_key) SELECT id, 'image/png', 'photos/' || id FROM people.person WHERE id IN ($1, $2)",
    )
    .bind(p.ada)
    .bind(twice)
    .execute(db)
    .await
    .unwrap();
    let racket = thing(&p, 1_000).await;
    let sale = json!({ "club_id": p.club, "person_id": twice, "lines": [{ "item_id": racket, "quantity": 1, "unit_minor": 1_000 }], "payments": [{ "method": "on_account", "amount_minor": 1_000, "payer_id": twice }] });
    p.made("/v1/desk/sales", sale).await;
    p.made("/v1/desk/entries", json!({ "club_id": p.club, "point_id": p.desk, "person_id": twice, "let_in": true, "note": "Known here" })).await;
    let phone = opened(&p, twice).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    assert_eq!(signs(&phone, &paper).await.status, 200);
    let says = async |who: Uuid, purpose: &str, agreed: bool| {
        p.made(&format!("/v1/people/{who}/consents"), json!({ "channel": "email", "purpose": purpose, "agreed": agreed, "how": "Said at the desk" })).await;
    };
    says(p.ada, "news", false).await;
    says(twice, "news", true).await;
    says(twice, "service", false).await;
    says(p.ada, "service", true).await;

    // Without a merge nothing of this moves to another person.
    for sql in [
        "UPDATE documents.document SET person_id = $1",
        "UPDATE access.entry SET person_id = $1",
        "UPDATE desk.sale SET person_id = $1",
        "UPDATE messages.consent SET person_id = $1",
    ] {
        let refused = sqlx::query(sql).bind(p.ada).execute(db).await.unwrap_err().to_string();
        assert!(refused.contains("moves only"), "{sql}: {refused}");
    }
    assert!(sqlx::query("UPDATE documents.document SET person_id = $1, signed_name = 'X'").bind(p.ada).execute(db).await.is_err());
    let both = p.staff.get(&format!("/v1/people/{}/merge/{twice}", p.ada)).await.body;
    let body = json!({ "other_id": twice, "other_version": both["other"]["version"], "reason": "Same card and address" });
    let done = p.if_match(both["keep"]["version"].as_i64().unwrap() as i32, "POST", &format!("/v1/people/{}/merge", p.ada), body).await;
    assert_eq!(done.status, 200, "{}", done.body);
    let charged = "SELECT a.person_id FROM desk.sale_payment sp JOIN billing.account a ON a.id = sp.account_id WHERE a.merged_into IS NULL";
    assert_eq!(p.one::<Uuid>(charged).await, p.ada);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM access.entry e JOIN people.person p ON p.id = e.person_id AND p.status = 'active'").await, 1);
    let paper = "SELECT count(*) FROM documents.document d JOIN people.person p ON p.id = d.person_id AND p.status = 'active' JOIN people.person s ON s.id = d.signer_person_id AND s.status = 'active'";
    assert_eq!(p.one::<i64>(paper).await, 1);
    let now = p.staff.get(&format!("/v1/people/{}/consents", p.ada)).await.body;
    let agreed = |purpose: &str| now.as_array().unwrap().iter().find(|c| c["channel"] == "email" && c["purpose"] == purpose).unwrap()["agreed"].clone();
    assert_eq!((agreed("news"), agreed("service")), (json!(false), json!(false)), "a no on either record is a no");
}
