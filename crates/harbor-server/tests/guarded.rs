//! What must not be possible at the desk: reading a link meant for somebody else, signing without the
//! right to, more money back than came in, and losing a paper or a no when two records become one.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, id, member, person, place};
use common::{Browser, Client, Reply, with_key, with_person};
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

fn own_program() -> Value {
    json!({ "name": "Mine", "kind": "webhook", "channel": "email", "url": "https://mail.invalid/mail" })
}

/// Email leaves only by a program of the club's own from now on. Answers with its id.
async fn only_the_program(p: &Place) -> String {
    let ways = p.staff.get("/v1/message-adapters").await.body;
    let made = p.made("/v1/message-adapters", own_program()).await;
    let off = p.if_match(1, "PUT", &format!("/v1/message-adapters/{}", id(&ways[0])), json!({ "switched_on": false })).await;
    assert_eq!(off.status, 200, "{}", off.body);
    made["adapter"]["id"].as_str().unwrap().to_string()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn to_write_messages_is_not_to_decide_where_they_go(pool: PgPool) {
    let p = place(pool).await;
    let writer = with_key(&p.app, &["messages.send"]).await;
    let ways = writer.get("/v1/message-adapters").await.body;
    let outbox = format!("/v1/message-adapters/{}", id(&ways[0]));
    let mut c = Client::new(&p.app).with("if-match", "\"1\"");
    c.headers.extend(writer.headers.clone());
    let switched = c.send("PUT", &outbox, Some(json!({ "switched_on": false }))).await.status;
    let added = writer.send("POST", "/v1/message-adapters", Some(own_program())).await.status;
    assert_eq!((switched.as_u16(), added.as_u16()), (403, 403));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_to_sign_never_leaves_by_a_way_nobody_approved(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    waiver(&p).await;
    only_the_program(&p).await;
    let r = ask(&p, p.leo, json!({ "send": true })).await;
    assert_eq!(r.status, 409, "{}", r.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_outside_is_never_allowed_to_carry_links(pool: PgPool) {
    let p = place(pool).await;
    let hook = format!("/v1/message-adapters/{}/links", only_the_program(&p).await);
    let by_key = p.if_match(1, "PUT", &hook, json!({ "approved": true })).await.status;
    let by_hand = sqlx::query("UPDATE messages.adapter SET links_by = '{}' WHERE kind = 'webhook'").execute(&p.app.pool).await;
    assert_eq!((by_key.as_u16(), by_hand.is_err()), (403, true));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn owners_hear_when_messages_begin_to_leave_another_way(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    Browser::staff(&p.app, "owner@example.com", &[]).await;
    Browser::staff(&p.app, "desk@example.com", &[("Front desk", None)]).await;
    only_the_program(&p).await;
    // Of the one added and the one switched off, by the way that was in use before, even when that is the one now off.
    p.app.run(Job::Send, None).await.unwrap();
    let told: Vec<(String, String, String)> =
        sqlx::query_as("SELECT m.address, m.state, a.kind FROM messages.message m JOIN messages.adapter a ON a.id = m.adapter_id ORDER BY m.id")
            .fetch_all(db)
            .await
            .unwrap();
    assert_eq!(told, vec![("owner@example.com".into(), "sent".into(), "outbox".into()); 2]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_that_waits_does_not_go_once_the_approval_is_taken_back(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    waiver(&p).await;
    assert_eq!(ask(&p, p.leo, json!({ "send": true })).await.status, 201);
    sqlx::query("UPDATE messages.adapter SET links_by = NULL").execute(&p.app.pool).await.unwrap();
    p.app.run(Job::Send, None).await.unwrap();
    assert_eq!(p.one::<String>("SELECT state FROM messages.message WHERE person_id IS NOT NULL").await, "not_sent");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_that_harbor_sends_is_shown_to_nobody_else(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    waiver(&p).await;
    let sent = ask(&p, p.leo, json!({ "send": true })).await;
    assert_eq!((sent.status.as_u16(), &sent.body["url"], &sent.body["sent"]), (201, &Value::Null, &json!(true)));
    assert!(!sent.body.to_string().contains("/sign#"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_paper_says_how_its_link_was_handed_over(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    waiver(&p).await;
    let shown = async |who: Uuid| p.staff.get(&format!("/v1/people/{who}/papers?club_id={}", p.club)).await.body["documents"][0].clone();
    let ben = person(&p.app.pool, p.club, "Ben", "1990-01-01").await;
    let phone = opened(&p, ben).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    assert_eq!(signs(&phone, &paper).await.status, 200);
    let doc = shown(ben).await;
    assert_eq!((&doc["signed_through"], &doc["link_by"], &doc["sent_to"]), (&json!("by_hand"), &json!("test"), &Value::Null));

    assert_eq!(ask(&p, p.leo, json!({ "send": true })).await.status, 201);
    let phone = holder(&p, &letter(&p).await);
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    for paper in papers.as_array().unwrap() {
        assert_eq!(signs(&phone, paper).await.status, 200);
    }
    let doc = shown(p.leo).await;
    assert_eq!((&doc["signed_through"], &doc["link_by"], &doc["sent_to"]), (&json!("email"), &json!("test"), &json!("ada@example.com")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_club_can_keep_links_out_of_the_hands_of_staff(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    waiver(&p).await;
    let rules = json!({ "club_id": p.club, "links_by_hand": false, "asks_code": false, "needs_proof": false, "version": 0 });
    let writer = with_key(&p.app, &["documents.write"]).await;
    assert_eq!(writer.send("PUT", "/v1/document-rules", Some(rules.clone())).await.status, 403);
    assert_eq!(p.staff.send("PUT", "/v1/document-rules", Some(rules.clone())).await.status, 200);
    assert_eq!(p.staff.send("PUT", "/v1/document-rules", Some(rules)).await.status, 412);
    assert_eq!(ask(&p, p.ada, json!({ "at_desk": true })).await.status, 201);
    assert_eq!(ask(&p, p.ada, json!({ "send": true })).await.status, 201);
    assert_eq!(ask(&p, p.ada, json!({})).await.status, 409);
}

/// The day passes on which every right to sign ends. Nobody changed anything.
async fn the_right_runs_out(p: &Place) {
    let db = &p.app.pool;
    sqlx::query("ALTER TABLE people.relationship DISABLE TRIGGER USER").execute(db).await.unwrap();
    sqlx::query("UPDATE people.relationship SET ends_on = current_date - 5").execute(db).await.unwrap();
    sqlx::query("ALTER TABLE people.relationship ENABLE TRIGGER USER").execute(db).await.unwrap();
}

fn of(papers: &Value, who: Uuid) -> Value {
    papers.as_array().unwrap().iter().find(|x| x["person_id"] == json!(who)).unwrap().clone()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_shows_nothing_once_the_right_is_over(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p).await;
    let phone = opened(&p, p.leo).await;
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    assert_eq!(papers.as_array().unwrap().len(), 2);
    the_right_runs_out(&p).await;
    let left = phone.get("/v1/sign").await.body;
    assert_eq!(left["papers"].as_array().unwrap().iter().map(|x| x["person"].clone()).collect::<Vec<_>>(), ["Ada Moss"]);
    assert!(!left.to_string().contains("Leo"));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_signed_copy_is_gone_with_the_right(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p).await;
    let phone = opened(&p, p.leo).await;
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    let signed = signs(&phone, &of(&papers, p.leo)).await;
    let copy = format!("/v1/sign/copies/{}", of(&signed.body["papers"], p.leo)["document_id"].as_str().unwrap());
    assert_eq!(phone.get(&copy).await.status, 200);
    the_right_runs_out(&p).await;
    assert_eq!(phone.get(&copy).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_is_signed_once_the_right_is_over(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p).await;
    let phone = opened(&p, p.leo).await;
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    agrees(&phone).await;
    the_right_runs_out(&p).await;
    assert_eq!(signs(&phone, &of(&papers, p.leo)).await.status, 409);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_closes_soon_after_the_last_signature(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p).await;
    let phone = opened(&p, p.ada).await;
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    for paper in papers.as_array().unwrap() {
        assert_eq!(signs(&phone, paper).await.status, 200);
    }
    let left: i64 = p.one("SELECT extract(epoch FROM expires_at - now())::bigint FROM documents.sign_link").await;
    assert!((1..=1800).contains(&left), "{left}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_ends_with_the_right_it_stands_on(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    waiver(&p).await;
    let phone = opened(&p, p.leo).await;
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    // Another right given beside it changes nothing for the link.
    sqlx::query("UPDATE people.relationship SET rights = '{sign_for,view}'").execute(db).await.unwrap();
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    sqlx::query("UPDATE people.relationship SET rights = '{view}'").execute(db).await.unwrap();
    assert_eq!(phone.get("/v1/sign").await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_ends_with_the_mailbox_it_was_sent_to(pool: PgPool) {
    let p = place(pool).await;
    p.sends().await;
    waiver(&p).await;
    assert_eq!(ask(&p, p.ada, json!({ "send": true })).await.status, 201);
    let phone = holder(&p, &letter(&p).await);
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    sqlx::query("UPDATE people.person_contact SET ended_at = now()").execute(&p.app.pool).await.unwrap();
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
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_is_over_when_its_signer_turns_out_to_be_a_child(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p).await;
    let una = person(&p.app.pool, p.club, "Una", "1990-01-01").await;
    sqlx::query("UPDATE people.person SET birth_date = NULL WHERE id = $1").bind(una).execute(&p.app.pool).await.unwrap();
    let path = format!("/v1/people/{una}/adult");
    let say = async |adult: bool| p.staff.send("PUT", &path, Some(json!({ "adult": adult, "how": "Saw an identity card" }))).await.status.as_u16();
    assert_eq!(say(true).await, 200);
    let phone = opened(&p, una).await;
    assert_eq!(phone.get("/v1/sign").await.status, 200);
    assert_eq!(say(false).await, 200);
    assert_eq!(phone.get("/v1/sign").await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_signs_any_more_for_a_child_who_grew_up(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    waiver(&p).await;
    let phone = opened(&p, p.leo).await;
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    agrees(&phone).await;
    sqlx::query("UPDATE people.person SET birth_date = current_date - interval '18 years 1 day' WHERE id = $1").bind(p.leo).execute(db).await.unwrap();
    assert_eq!(signs(&phone, &of(&papers, p.leo)).await.status, 409);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 0);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_link_after_growing_up_goes_to_themselves(pool: PgPool) {
    let p = place(pool).await;
    waiver(&p).await;
    sqlx::query("UPDATE people.person SET birth_date = current_date - interval '18 years 1 day' WHERE id = $1").bind(p.leo).execute(&p.app.pool).await.unwrap();
    let r = ask(&p, p.leo, json!({ "signer_person_id": p.ada })).await;
    assert_eq!(r.body["papers"], json!(["Waiver for Ada Moss"]));
    assert_eq!(ask(&p, p.leo, json!({})).await.body["signer"], "Leo Moss");
}

async fn thing(p: &Place, price: i64) -> Uuid {
    id(&p
        .made("/v1/stock", json!({ "club_id": p.club, "name": "Racket", "barcodes": [], "price_minor": price, "tax_rate": 0, "counted": false, "on_hand": 0 }))
        .await)
}

async fn sold(p: &Place, racket: Uuid, n: i32, pay: Value) -> Value {
    let body = json!({ "club_id": p.club, "point_id": p.desk, "person_id": p.ada, "lines": [{ "item_id": racket, "quantity": n, "unit_minor": 1_000 }], "payments": pay });
    p.made("/v1/desk/sales", body).await
}

/// One racket of this sale back, and what the answer was.
async fn back(p: &Place, who: &Client, sale: &Value, pay: Value) -> u16 {
    let body = json!({ "point_id": p.desk, "reason": "Wrong size", "lines": [{ "line_id": sale["lines"][0]["id"], "quantity": 1, "to_shelf": true }], "payments": pay });
    let mut c = Client::new(&p.app).with("idempotency-key", &Uuid::now_v7().to_string());
    c.headers.extend(who.headers.clone());
    c.send("POST", &format!("/v1/desk/sales/{}/returns", id(sale)), Some(body)).await.status.as_u16()
}

fn cash() -> Value {
    json!([{ "method": "cash", "amount_minor": 1_000 }])
}

fn owed(p: &Place) -> Value {
    json!([{ "method": "on_account", "amount_minor": 1_000, "payer_id": p.ada }])
}

/// A thing to sell, an open drawer, and somebody at the desk who may not refund.
async fn till(p: &Place) -> (Uuid, Client) {
    let racket = thing(p, 1_000).await;
    p.made("/v1/desk/drawers", json!({ "point_id": p.desk, "float_minor": 50_000 })).await;
    (racket, with_person(&p.app, &["desk.use"]).await)
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_goes_back_the_way_it_came(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let (racket, clerk) = till(&p).await;
    let check = json!([{ "method": "check", "amount_minor": 1_000, "reference": "1042" }]);
    for pay in [owed(&p), check] {
        let sale = sold(&p, racket, 1, pay.clone()).await;
        assert_eq!(back(&p, &clerk, &sale, cash()).await, 403, "nobody paid cash for this");
        assert_eq!(back(&p, &clerk, &sale, pay).await, 201);
    }
    let chief = with_person(&p.app, &["desk.use", "billing.refund"]).await;
    let sale = sold(&p, racket, 1, owed(&p)).await;
    assert_eq!(back(&p, &chief, &sale, cash()).await, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_more_goes_back_one_way_than_came_in_by_it(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let (racket, clerk) = till(&p).await;
    // Paid half and half, and given back in two returns.
    let halves = json!([{ "method": "cash", "amount_minor": 1_000 }, { "method": "on_account", "amount_minor": 1_000, "payer_id": p.ada }]);
    let sale = sold(&p, racket, 2, halves).await;
    assert_eq!(back(&p, &clerk, &sale, cash()).await, 201);
    assert_eq!(back(&p, &clerk, &sale, cash()).await, 403);
    let now = p.staff.get(&format!("/v1/desk/sales/{}", id(&sale))).await.body;
    assert_eq!(
        now["payments"].as_array().unwrap().iter().map(|x| (x["method"].clone(), x["left_minor"].clone())).collect::<Vec<_>>(),
        [(json!("on_account"), json!(1_000)), (json!("cash"), json!(0))]
    );
    assert_eq!(back(&p, &clerk, &sale, owed(&p)).await, 201);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_way_the_club_no_longer_takes_still_gives_back(pool: PgPool) {
    let p = place(pool).await.signed_in().await;
    let (racket, clerk) = till(&p).await;
    let sale = sold(&p, racket, 1, owed(&p)).await;
    let ways = p.staff.send("PUT", "/v1/desk/pay-methods", Some(json!({ "club_id": p.club, "methods": ["cash"] }))).await;
    assert_eq!(ways.status, 200, "{}", ways.body);
    assert_eq!(back(&p, &clerk, &sale, owed(&p)).await, 201);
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
        ("a new webhook", "secret", hook),
        ("a new secret for it", "secret", once("c", &rotate, json!({}), Some(1)).await),
        ("a way to send", "secret", once("d", "/v1/message-adapters", texts, None).await),
        ("a link to sign", "url", once("e", &format!("/v1/people/{}/sign-links", p.leo), json!({ "address": HERE }), None).await),
        ("a new screen", "code", machine),
        ("a new code for it", "code", once("f", &code, json!({}), None).await),
    ];
    let kept: String = p.one("SELECT string_agg(response::text, ' ') FROM platform.request_key").await;
    // Each is looked at, so that one that is kept does not hide the next.
    let mut wrong = Vec::new();
    for (what, field, (made, again)) in all {
        assert!(made.status.is_success(), "{what}: {}", made.body);
        let secret = made.body[field].as_str().unwrap();
        assert!(secret.len() > 10, "{what}");
        if kept.contains(secret) {
            wrong.push(format!("{what}: kept"));
        }
        if again.body.to_string().contains(secret) {
            wrong.push(format!("{what}: shown again"));
        }
        if (made.status, &made.body["shown_once"], &again.body["shown_once"]) != (again.status, &Value::Null, &json!(true)) {
            wrong.push(format!("{what}: does not say that it was shown once"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Ada, and the other record Ada has. Both have an account.
async fn twice(p: &Place) -> Uuid {
    let (db, other) = (&p.app.pool, person(&p.app.pool, p.club, "Ada", "1985-02-03").await);
    member(db, other, &[other], p.club, p.plan, "active").await;
    member(db, p.ada, &[p.ada], p.club, p.plan, "active").await;
    other
}

async fn made_one(p: &Place, other: Uuid) {
    let both = p.staff.get(&format!("/v1/people/{}/merge/{other}", p.ada)).await.body;
    let body = json!({ "other_id": other, "other_version": both["other"]["version"], "reason": "Same card and address" });
    let done = p.if_match(both["keep"]["version"].as_i64().unwrap() as i32, "POST", &format!("/v1/people/{}/merge", p.ada), body).await;
    assert_eq!(done.status, 200, "{}", done.body);
}

/// A sale on account and a visit of this person.
async fn comes_and_buys(p: &Place, who: Uuid) {
    let racket = thing(p, 1_000).await;
    let sale = json!({ "club_id": p.club, "person_id": who, "lines": [{ "item_id": racket, "quantity": 1, "unit_minor": 1_000 }], "payments": [{ "method": "on_account", "amount_minor": 1_000, "payer_id": who }] });
    p.signed_in().await.made("/v1/desk/sales", sale).await;
    p.signed_in()
        .await
        .made("/v1/desk/entries", json!({ "club_id": p.club, "point_id": p.desk, "person_id": who, "let_in": true, "note": "Known here" }))
        .await;
}

async fn signs_a_paper(p: &Place, who: Uuid) {
    waiver(p).await;
    let phone = opened(p, who).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    assert_eq!(signs(&phone, &paper).await.status, 200);
}

async fn says(p: &Place, who: Uuid, purpose: &str, agreed: bool) {
    p.made(&format!("/v1/people/{who}/consents"), json!({ "channel": "email", "purpose": purpose, "agreed": agreed, "how": "Said at the desk" })).await;
}

async fn says_to_photos(p: &Place, who: Uuid, agreed: bool) {
    sqlx::query(
        "INSERT INTO privacy.consent (id, person_id, about, agreed, wording_id, how, given_by_id, actor)
         SELECT $1, $2, 'photo', $3, id, 'Said at the desk', $2, '{}' FROM privacy.wording WHERE about = 'photo'",
    )
    .bind(Uuid::now_v7())
    .bind(who)
    .bind(agreed)
    .execute(&p.app.pool)
    .await
    .unwrap();
}

/// Consent, limits and requests of the record that goes are about the one that stays. Nobody is less limited than before.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn privacy_follows_a_merge(pool: PgPool) {
    let p = place(pool).await;
    let other = twice(&p).await;
    says_to_photos(&p, other, false).await;
    says_to_photos(&p, p.ada, true).await;
    for (who, what) in [(p.ada, "news"), (other, "news"), (other, "use")] {
        sqlx::query("INSERT INTO privacy.limit_on (id, person_id, what, why, made_by) VALUES ($1, $2, $3, 'Asked for it', '{}')")
            .bind(Uuid::now_v7())
            .bind(who)
            .bind(what)
            .execute(&p.app.pool)
            .await
            .unwrap();
    }
    // Somebody agreed to erase one record after looking at that one only.
    let erasure = Uuid::now_v7();
    sqlx::query("INSERT INTO privacy.erasure (id, person_id, why, asked_by) VALUES ($1, $2, 'x', '{}')")
        .bind(erasure)
        .bind(other)
        .execute(&p.app.pool)
        .await
        .unwrap();
    let both = p.staff.get(&format!("/v1/people/{}/merge/{other}", p.ada)).await.body;
    assert!(both["stops"][0]["text"].as_str().unwrap().contains("is being erased"), "{both}");
    sqlx::query("UPDATE privacy.erasure SET stopped_at = now()").execute(&p.app.pool).await.unwrap();

    made_one(&p, other).await;
    let agreed: bool = p.one("SELECT agreed FROM privacy.consent WHERE about = 'photo' ORDER BY id DESC LIMIT 1").await;
    let whose: i64 = p.one("SELECT count(DISTINCT (person_id, given_by_id)) FROM privacy.consent WHERE given_by_id IS NOT NULL").await;
    assert_eq!((agreed, whose), (false, 1));
    for what in ["news", "use"] {
        let limited: bool = sqlx::query_scalar("SELECT privacy.limited($1, $2)").bind(p.ada).bind(what).fetch_one(&p.app.pool).await.unwrap();
        assert!(limited, "{what}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nothing_moves_to_another_person_without_a_merge(pool: PgPool) {
    let p = place(pool).await;
    let other = twice(&p).await;
    comes_and_buys(&p, other).await;
    signs_a_paper(&p, other).await;
    says(&p, other, "news", true).await;
    says_to_photos(&p, other, true).await;
    let mut moved = Vec::new();
    for sql in [
        "UPDATE documents.document SET person_id = $1",
        "UPDATE documents.document SET signer_person_id = $1",
        "UPDATE access.entry SET person_id = $1",
        "UPDATE desk.sale SET person_id = $1",
        "UPDATE desk.sale_payment SET account_id = (SELECT id FROM billing.account WHERE person_id = $1)",
        "UPDATE messages.consent SET person_id = $1",
        "UPDATE privacy.consent SET person_id = $1",
        "UPDATE privacy.consent SET given_by_id = $1",
        "UPDATE documents.document SET person_id = $1, signed_name = 'X'",
    ] {
        let mut tx = p.app.pool.begin().await.unwrap();
        if sqlx::query(sql).bind(p.ada).execute(&mut *tx).await.is_ok() && tx.commit().await.is_ok() {
            moved.push(sql);
        }
    }
    assert!(moved.is_empty(), "{moved:#?}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn money_and_visits_follow_a_merge(pool: PgPool) {
    let p = place(pool).await;
    let other = twice(&p).await;
    comes_and_buys(&p, other).await;
    made_one(&p, other).await;
    let whose = "SELECT a.person_id FROM desk.sale_payment sp JOIN billing.account a ON a.id = sp.account_id WHERE a.merged_into IS NULL";
    assert_eq!(p.one::<Uuid>(whose).await, p.ada, "charged to");
    assert_eq!(p.one::<Uuid>("SELECT person_id FROM desk.sale").await, p.ada, "sold to");
    assert_eq!(p.one::<Uuid>("SELECT person_id FROM access.entry").await, p.ada, "came in");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_follow_a_merge(pool: PgPool) {
    let p = place(pool).await;
    let other = twice(&p).await;
    signs_a_paper(&p, other).await;
    made_one(&p, other).await;
    assert_eq!(p.one::<Uuid>("SELECT person_id FROM documents.document").await, p.ada);
    assert_eq!(p.one::<Uuid>("SELECT signer_person_id FROM documents.document").await, p.ada);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_can_be_there_once_stops_no_merge(pool: PgPool) {
    let p = place(pool).await;
    let other = twice(&p).await;
    sqlx::query(
        "INSERT INTO people.person_photo (person_id, content_type, object_key) SELECT id, 'image/png', 'photos/' || id FROM people.person WHERE id IN ($1, $2)",
    )
    .bind(p.ada)
    .bind(other)
    .execute(&p.app.pool)
    .await
    .unwrap();
    made_one(&p, other).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_no_on_either_record_is_a_no(pool: PgPool) {
    let p = place(pool).await;
    let other = twice(&p).await;
    says(&p, p.ada, "news", false).await;
    says(&p, other, "news", true).await;
    says(&p, other, "service", false).await;
    says(&p, p.ada, "service", true).await;
    made_one(&p, other).await;
    let now = p.staff.get(&format!("/v1/people/{}/consents", p.ada)).await.body;
    let agreed = |purpose: &str| now.as_array().unwrap().iter().find(|c| c["channel"] == "email" && c["purpose"] == purpose).unwrap()["agreed"].clone();
    assert_eq!((agreed("news"), agreed("service")), (json!(false), json!(false)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn everything_at_the_desk_follows_a_merge(pool: PgPool) {
    let p = place(pool).await;
    let (db, other) = (&p.app.pool, twice(&p).await);
    let asks = json!([{ "key": "asthma", "label": "Anything about breathing?", "type": "text", "health": true }]);
    let t = p.template("waiver", "Waiver", "I know the risks.", asks).await;
    p.made("/v1/document-requirements", json!({ "template_id": t })).await;
    let phone = opened(&p, other).await;
    agrees(&phone).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    let body = json!({ "person_id": other, "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "Ada Moss", "agreed": true, "health_agreed": true, "answers": { "asthma": "An inhaler" } });
    let signed = phone.send("POST", "/v1/sign", Some(body)).await;
    assert_eq!(signed.status, 200, "{}", signed.body);
    p.made(&format!("/v1/people/{other}/cards"), json!({ "value": "TW77" })).await;
    p.made(&format!("/v1/people/{other}/notes"), json!({ "body": "Left a racket", "at_desk": true })).await;
    p.made(&format!("/v1/people/{other}/hold"), json!({ "why": "A letter from a lawyer" })).await;
    p.made("/v1/desk/guests", json!({ "club_id": p.club, "host_person_id": other, "name": "Una" })).await;
    sqlx::query("INSERT INTO documents.attachment (id, person_id, name, content_type, object_key, file_sha256, size_bytes, added_by) VALUES (gen_random_uuid(), $1, 'school.pdf', 'application/pdf', 'x', 'x', 1, '{}')")
        .bind(other)
        .execute(db)
        .await
        .unwrap();
    comes_and_buys(&p, other).await;
    p.made("/v1/desk/loans", json!({ "club_id": p.club, "person_id": other, "item": "Lock 14" })).await;
    says(&p, other, "news", true).await;
    made_one(&p, other).await;

    let nurse = with_key(&p.app, &["documents.read", "health.read"]).await;
    let papers = nurse.get(&format!("/v1/people/{}/papers", p.ada)).await.body;
    assert_eq!((&papers["needed"], &papers["attachments"][0]["name"]), (&json!([]), &json!("school.pdf")), "{papers}");
    assert_eq!(papers["hold"]["why"], "A letter from a lawyer");
    let health = nurse.get(&format!("/v1/documents/{}/health-answers", id(&papers["documents"][0]))).await;
    assert_eq!(health.body[0]["value"], "An inhaler", "{}", health.body);
    let card = p.scan("TW77").await["card"].clone();
    assert_eq!((&card["person_id"], &card["visits_this_month"]), (&json!(p.ada), &json!(1)), "{card}");
    assert!(card["todos"].as_array().unwrap().iter().any(|t| t["text"] == "Left a racket"), "{card}");

    // Asked of the database itself, so that a table added later is looked at too.
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT k.conrelid::regclass::text, a.attname::text FROM pg_constraint k JOIN pg_attribute a ON a.attrelid = k.conrelid AND a.attnum = k.conkey[1]
         JOIN pg_class t ON t.oid = k.conrelid JOIN pg_namespace n ON n.oid = t.relnamespace
         WHERE k.contype = 'f' AND k.confrelid = 'people.person'::regclass AND n.nspname IN ('access', 'desk', 'documents', 'messages')",
    )
    .fetch_all(db)
    .await
    .unwrap();
    assert!(columns.len() > 10, "{columns:?}");
    for (table, column) in columns {
        let left = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table} WHERE {column} = $1"));
        assert_eq!(sqlx::query_scalar::<_, i64>(left).bind(other).fetch_one(db).await.unwrap(), 0, "{table}.{column}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn papers_that_are_being_deleted_stop_a_merge(pool: PgPool) {
    let p = place(pool).await;
    let (db, other) = (&p.app.pool, twice(&p).await);
    let look = async || p.staff.get(&format!("/v1/people/{}/merge/{other}", p.ada)).await.body;
    for deleted in [p.ada, other] {
        sqlx::query("INSERT INTO documents.forget_request (person_id, why, asked_by, approved_by, approved_at) VALUES ($1, 'They asked', '{}', '{}', now())")
            .bind(deleted)
            .execute(db)
            .await
            .unwrap();
        let both = look().await;
        assert_eq!(both["stops"][0]["person_id"], json!(deleted), "{both}");
        assert!(both["stops"][0]["text"].as_str().unwrap().contains("are being deleted"), "{both}");
        let body = json!({ "other_id": other, "other_version": both["other"]["version"], "reason": "Same card" });
        let version = both["keep"]["version"].as_i64().unwrap() as i32;
        let refused = p.if_match(version, "POST", &format!("/v1/people/{}/merge", p.ada), body).await;
        assert_eq!(refused.status, 409, "{}", refused.body);
        assert!(refused.body["detail"].as_str().unwrap().contains("are being deleted"), "{}", refused.body);
        sqlx::query("DELETE FROM documents.forget_request").execute(db).await.unwrap();
    }
    // A wish nobody agreed to yet comes along, and what differs is said.
    sqlx::query("INSERT INTO documents.forget_request (person_id, why, asked_by) SELECT id, 'They asked', '{}' FROM people.person WHERE id IN ($1, $2)")
        .bind(p.ada)
        .bind(other)
        .execute(db)
        .await
        .unwrap();
    says(&p, p.ada, "news", true).await;
    says(&p, other, "news", false).await;
    let both = look().await;
    assert_eq!(both["stops"], json!([]));
    let settles = both["settles"].to_string();
    assert!(settles.contains("It becomes one request.") && settles.contains("no to news by email. The no is kept."), "{settles}");
    made_one(&p, other).await;
}
