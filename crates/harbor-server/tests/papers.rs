//! Templates, signing, letters and files, on a real database.
#![allow(clippy::unwrap_used)]

mod common;

use common::club::{self, ADA, BEN, CAM, Club, DOT, EVE, FAMILY, NORTH, SOLO, SOUTH, day};
use common::desk::{ALLOWED, Place, agrees, id, member, place};
use common::{Client, Reply, with_key};
use harbor::app::Job;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const WAIVER: &str = "# What this is\n\nI, {{signer}}, say that {{full_name}} may take part at {{club}}.\n\n- Swimming\n- Climbing";

async fn asks(p: &Place, template: Uuid, more: Value) -> Value {
    let mut body = json!({ "template_id": template });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    p.made("/v1/document-requirements", body).await
}

async fn link(p: &Place, person: Uuid, more: Value) -> Reply {
    let mut body = json!({ "address": "https://harbor.example.com" });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    p.post(&format!("/v1/people/{person}/sign-links"), body).await
}

fn holder(p: &Place, made: &Value) -> Client {
    let url = made["url"].as_str().unwrap();
    Client::new(&p.app)
        .with("x-harbor-link", url.split_once("/sign#").unwrap().1)
        .with("user-agent", "Test phone")
        .with("x-forwarded-for", "10.0.0.1, 203.0.113.9, 198.51.100.7")
}

fn signature(paper: &Value, more: Value) -> Value {
    let mut body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "Ada Moss", "agreed": true, "may_sign": true });
    body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    body
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_parent_signs_for_a_child_and_the_door_opens(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let questions = json!([{ "key": "swims", "label": "Can Leo swim?", "type": "yes_no", "needed": true }, { "key": "asthma", "label": "Anything about breathing?", "type": "text", "health": true }]);
    let waiver = p.template("waiver", "Waiver", WAIVER, questions).await;
    asks(&p, waiver, json!({ "age_to": 17, "stops_entry": true, "renew_months": 12 })).await;
    let desk = async |who: Uuid| p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await.body["decision"]["reason"].clone();
    assert_eq!((desk(p.leo).await, desk(p.ada).await), (json!("unsigned"), json!("ok")));

    let made = link(&p, p.leo, json!({})).await;
    assert_eq!((made.status.as_u16(), &made.body["signer"], &made.body["papers"]), (201, &json!("Ada Moss"), &json!(["Waiver for Leo Moss"])));
    let phone = holder(&p, &made.body);
    let page = phone.get("/v1/sign").await.body;
    let paper = page["papers"][0].clone();
    assert!(paper["body"].as_str().unwrap().contains("I, Ada Moss, say that Leo Moss may take part at Tidewater North."));

    let send = |more: Value| phone.send("POST", "/v1/sign", Some(signature(&paper, more)));
    // Agreeing to sign without paper is a step of its own, with the words that were on the screen.
    assert_eq!(send(json!({ "answers": { "swims": true } })).await.body["field"], "electronic");
    let agree = |yes: bool, text: Value| phone.send("POST", "/v1/sign/electronic", Some(json!({ "agreed": yes, "text": text })));
    assert_eq!(agree(false, page["electronic"].clone()).await.status, 422);
    assert_eq!(agree(true, json!("Something else")).await.status, 409);
    let now = agree(true, page["electronic"].clone()).await;
    assert_eq!((now.status.as_u16(), &now.body["electronic"]), (200, &Value::Null));
    assert_eq!(send(json!({ "answers": { "swims": true }, "may_sign": false })).await.body["field"], "may_sign");
    let swims = json!({ "swims": true, "asthma": "An inhaler, in the blue bag" });
    assert_eq!(send(json!({ "answers": {} })).await.body["field"], "swims");
    assert_eq!(send(json!({ "answers": { "swims": "maybe" } })).await.status, 422);
    assert_eq!(send(json!({ "answers": swims, "agreed": false })).await.status, 422);
    assert_eq!(send(json!({ "answers": swims, "text_sha256": "0" })).await.status, 409);
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 0);
    // Two taps on the button at once.
    let drawn = json!({ "answers": swims, "drawn": [[[0.1, 0.5], [0.4, 0.2], [0.9, 0.8]]] });
    let (a, b) = tokio::join!(send(drawn.clone()), send(drawn));
    assert_eq!((a.status.as_u16(), b.status.as_u16(), &a.body["finished"]), (200, 200, &json!(true)));
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 1);
    assert_eq!(desk(p.leo).await, "ok");

    // The copy: who, when, from where, and never the health answer.
    let papers = p.staff.get(&format!("/v1/people/{}/papers", p.leo)).await.body;
    let doc = &papers["documents"][0];
    assert_eq!(
        (&doc["signed_name"], &doc["signed_as"], &doc["signed_through"], &doc["has_health_answers"]),
        (&json!("Ada Moss"), &json!("guardian"), &json!("by_hand"), &json!(true))
    );
    assert!(doc["good_until"].is_string() && papers["needed"].as_array().unwrap().is_empty());
    let file = p.staff.get(&format!("/v1/documents/{}/file", id(doc))).await;
    assert!(file.bytes.starts_with(b"%PDF"));
    assert_eq!(phone.get(&format!("/v1/sign/copies/{}", id(doc))).await.bytes, file.bytes);
    // Not the one the caller wrote in front.
    assert_eq!(p.one::<Value>("SELECT signed_from FROM documents.document").await["address"], "203.0.113.9");
    let r = p.staff.get(&format!("/v1/documents/{}/health-answers", id(doc))).await;
    assert_eq!(r.status, 403, "the right to documents does not read health");
    // Who opened it is written down once an hour for each of them, and so is who was refused. No line holds an answer.
    p.staff.get(&format!("/v1/documents/{}/file", id(doc))).await;
    let lines: Vec<(String, String, Uuid)> =
        sqlx::query_as("SELECT action, actor->>'kind', person_id FROM platform.audit_log WHERE action IN ('document.opened', 'health_answers.refused', 'document.signed') ORDER BY id")
            .fetch_all(&p.app.pool)
            .await
            .unwrap();
    let line = |action: &str, kind: &str| (action.to_string(), kind.to_string(), p.leo);
    assert_eq!(
        lines,
        [line("document.signed", "person"), line("document.opened", "staff"), line("document.opened", "person"), line("health_answers.refused", "staff")]
    );
    assert!(!p.one::<String>("SELECT string_agg(a::text, ' ') FROM platform.audit_log a").await.contains("inhaler"));

    // Nobody can change it: not through the database, and a changed file is not handed out.
    for sql in ["UPDATE documents.document SET signed_name = 'X'", "DELETE FROM documents.document", "UPDATE documents.answer SET value = 'true'"] {
        assert!(sqlx::query(sql).execute(&p.app.pool).await.is_err(), "{sql}");
    }
    let key: String = p.one("SELECT object_key FROM documents.document").await;
    assert!(p.app.files.put(&key, b"%PDF another".to_vec()).await.is_err(), "the storage lets nobody write over it");
    p.app.files.let_go(&key).await.unwrap();
    p.app.files.put(&key, b"%PDF another".to_vec()).await.unwrap();
    assert_eq!(p.staff.get(&format!("/v1/documents/{}/file", id(doc))).await.status, 409);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_link_holds_only_while_it_should(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    let waiver = p.template("waiver", "Waiver", WAIVER, json!([])).await;
    assert_eq!(link(&p, p.leo, json!({})).await.status, 409, "there is nothing to sign yet");
    asks(&p, waiver, json!({})).await;
    // One link covers the whole family. A child cannot sign, and a stranger is not asked to.
    let made = link(&p, p.ada, json!({})).await.body;
    assert_eq!(made["papers"], json!(["Waiver for Ada Moss", "Waiver for Leo Moss"]));
    assert_eq!(link(&p, p.leo, json!({ "signer_person_id": p.leo })).await.body["papers"], Value::Null);
    let phone = holder(&p, &made);
    agrees(&phone).await;
    let papers = phone.get("/v1/sign").await.body["papers"].clone();
    let for_leo = papers.as_array().unwrap().iter().find(|x| x["person_id"] == json!(p.leo)).unwrap();
    // The right to sign ends between opening and signing.
    sqlx::query("UPDATE people.relationship SET ends_on = current_date - 5").execute(db).await.unwrap();
    assert_eq!(phone.send("POST", "/v1/sign", Some(signature(for_leo, json!({})))).await.status, 401);
    let phone = holder(&p, &link(&p, p.ada, json!({})).await.body);
    agrees(&phone).await;
    // A name changed, so the text is another one.
    sqlx::query("UPDATE people.person SET last_name = 'Reyes' WHERE id = $1").bind(p.ada).execute(db).await.unwrap();
    let own = papers.as_array().unwrap().iter().find(|x| x["person_id"] == json!(p.ada)).unwrap();
    assert_eq!(phone.send("POST", "/v1/sign", Some(signature(own, json!({})))).await.status, 409);
    sqlx::query("UPDATE documents.sign_link SET expires_at = now()").execute(db).await.unwrap();
    let r = phone.get("/v1/sign").await;
    assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("link_over")));
    assert_eq!(Client::new(&p.app).with("x-harbor-link", "guess").get("/v1/sign").await.status, 401);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_nobody_confirmed_signs_and_pays_for_nothing(pool: PgPool) {
    let p = place(pool).await;
    let db = &p.app.pool;
    member(db, p.leo, &[p.leo], p.club, p.plan, "active").await;
    let waiver = p.template("waiver", "Waiver", WAIVER, json!([])).await;
    asks(&p, waiver, json!({ "age_to": 17 })).await;
    let payers = async || p.one::<i64>("SELECT cardinality(desk.payers(c.id, current_date))::bigint FROM people.person c WHERE c.first_name = 'Leo'").await;
    assert_eq!(payers().await, 2);
    let made = link(&p, p.leo, json!({})).await.body;
    assert_eq!(made["signer"], "Ada Moss");
    let phone = holder(&p, &made);
    agrees(&phone).await;
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();

    // The link that is out signs nothing for the child now, and there is nobody to send another one to.
    sqlx::query("UPDATE people.relationship SET confirmed = false").execute(db).await.unwrap();
    assert_eq!(phone.send("POST", "/v1/sign", Some(signature(&paper, json!({})))).await.status, 409);
    assert!(!phone.get("/v1/sign").await.body.to_string().contains("Leo"), "nor does it show anything of the child");
    for more in [json!({}), json!({ "signer_person_id": p.ada })] {
        let r = link(&p, p.leo, more).await;
        assert_eq!((r.status.as_u16(), &r.body["type"]), (409, &json!("right_unconfirmed")), "{}", r.body);
    }
    assert_eq!(payers().await, 1);
    let tie: Uuid = sqlx::query_scalar("SELECT id FROM people.relationship").fetch_one(db).await.unwrap();
    let said = p.staff.send("PUT", &format!("/v1/relationships/{tie}/proof"), Some(json!({ "how": "Saw the papers" }))).await;
    assert_eq!((said.status.as_u16(), said.body["detail"].as_str()), (409, Some("Nobody has confirmed this right yet. Confirm it first.")));
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 0);

    // The desk says who it is about, on the card of either.
    for who in [p.ada, p.leo] {
        let card = p.staff.get(&format!("/v1/desk/people/{who}?club_id={}", p.club)).await.body;
        let says: Vec<&Value> = card["todos"].as_array().unwrap().iter().filter(|t| t["code"] == "unconfirmed").map(|t| &t["text"]).collect();
        assert_eq!(says, ["Nobody has confirmed that Ada Moss can pay for and sign for Leo Moss."], "{card}");
    }
    let rights = p.staff.get(&format!("/v1/desk/people/{}/rights?club_id={}", p.leo, p.club)).await.body;
    assert_eq!((&rights[0]["can_confirm"], &rights[0]["emails"]), (&json!(false), &json!([])), "a key confirms nothing: {rights}");

    sqlx::query("UPDATE people.relationship SET confirmed = true").execute(db).await.unwrap();
    assert_eq!((payers().await, &link(&p, p.leo, json!({})).await.body["signer"]), (2, &json!("Ada Moss")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_text_is_signed_again_only_where_the_club_says(pool: PgPool) {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada], p.club, p.plan, "active").await;
    let waiver = p.template("waiver", "Waiver", WAIVER, json!([])).await;
    asks(&p, waiver, json!({ "plan_id": p.plan, "each_version": true })).await;
    let made = link(&p, p.ada, json!({ "at_desk": true })).await.body;
    let desk = holder(&p, &made);
    agrees(&desk).await;
    let paper = desk.get("/v1/sign").await.body["papers"][0].clone();
    assert_eq!(desk.send("POST", "/v1/sign", Some(signature(&paper, json!({})))).await.status, 200);
    let need = async || p.staff.get(&format!("/v1/people/{}/papers", p.ada)).await.body["needed"].clone();
    assert_eq!(need().await, json!([]));
    assert_eq!(p.one::<String>("SELECT witnessed_by->>'name' FROM documents.document").await, "Jo Ek");

    let path = format!("/v1/document-templates/{waiver}");
    assert!(sqlx::query("UPDATE documents.template_version SET body = 'Changed'").execute(&p.app.pool).await.is_err(), "a published text is fixed");
    let text = json!({ "title": "Waiver", "body": "A new text." });
    assert_eq!(p.if_match(0, "PUT", &format!("{path}/draft"), text.clone()).await.status, 200);
    assert_eq!(p.if_match(0, "PUT", &format!("{path}/draft"), text.clone()).await.status, 412);
    assert_eq!(p.if_match(1, "PUT", &format!("{path}/draft"), json!({ "title": "W", "body": "{{shoe}}" })).await.status, 422);
    assert_eq!(need().await, json!([]), "a draft asks nobody");
    assert_eq!(p.staff.get(&format!("{path}/publish")).await.body["sign_again"], 1);
    assert_eq!(p.if_match(1, "POST", &format!("{path}/publish"), json!({})).await.status, 200);
    assert_eq!(need().await[0]["why"], "new_text");
    // The end of a year asks again as well.
    assert_eq!(p.post(&format!("{path}/retire"), json!({})).await.status, 409, "something still asks for it");
    let list = p.staff.get(&format!("/v1/documents/unsigned?club_id={}", p.club)).await.body;
    assert_eq!((&list["count"], &list["people"][0]["name"]), (&json!(1), &json!("Ada Moss")));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_event_files_its_letter_once(pool: PgPool) {
    let p = place(pool).await;
    let m = member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "frozen").await;
    let letter = p.template("letter", "Your freeze", "Dear {{first_name}},\n\nYour {{plan}} plan is frozen until {{frozen_until}}.", json!([])).await;
    p.made("/v1/letter-rules", json!({ "event_type": "membership.state_changed:frozen", "template_id": letter })).await;
    assert_eq!(p.post("/v1/letter-rules", json!({ "event_type": "membership.state_changed:frozen", "template_id": letter })).await.status, 409);
    assert_eq!(p.post("/v1/letter-rules", json!({ "event_type": "membership.nonsense", "template_id": letter })).await.status, 422);
    p.app.run(Job::Route, None).await.unwrap();
    let mut tx = p.app.pool.begin().await.unwrap();
    for (version, to) in [(2, "frozen"), (3, "active")] {
        harbor::change::event(&mut tx, &json!({}), "membership.state_changed", ("membership", m), version, json!({ "to": to })).await.unwrap();
    }
    tx.commit().await.unwrap();
    let (a, b) = tokio::join!(p.app.run(Job::Route, None), p.app.run(Job::Route, None));
    a.unwrap();
    b.unwrap();
    // Looked at once more, as after a stop halfway.
    sqlx::query("UPDATE platform.outbox_event SET routed_at = NULL").execute(&p.app.pool).await.unwrap();
    p.app.run(Job::Route, None).await.unwrap();
    assert_eq!(p.one::<i64>("SELECT count(*) FROM documents.document").await, 2, "one for each of them");
    let body: String = p.one("SELECT body FROM documents.document ORDER BY body LIMIT 1").await;
    assert_eq!(body, "Dear Ada,\n\nYour Family plan is frozen until not recorded.");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn files_are_kept_and_taken_off(pool: PgPool) {
    let p = place(pool).await;
    let put = async |name: &str, bytes: &[u8]| {
        let mut r = axum::http::Request::builder().method("POST").uri(format!("/v1/people/{}/attachments?name={name}", p.ada));
        for (n, v) in &p.staff.headers {
            r = r.header(n, v);
        }
        tower::ServiceExt::oneshot(harbor::app::router(p.app.clone()), r.body(axum::body::Body::from(bytes.to_vec())).unwrap()).await.unwrap().status().as_u16()
    };
    assert_eq!((put("school.pdf", b"%PDF-1.7 x").await, put("page.html", b"<script>").await), (201, 422));
    let papers = async || p.staff.get(&format!("/v1/people/{}/papers", p.ada)).await.body["attachments"].clone();
    let file = id(&papers().await[0]);
    let r = p.staff.get(&format!("/v1/attachments/{file}/file")).await;
    assert_eq!((r.bytes.as_slice(), r.headers["x-content-type-options"].to_str().unwrap()), (b"%PDF-1.7 x".as_slice(), "nosniff"));
    // It is saved and never opened next to Harbor, and a file that changed is not given out.
    let head = |name: &str| r.headers[name].to_str().unwrap().to_string();
    assert!(head("content-disposition").starts_with("attachment") && head("content-security-policy").contains("sandbox"));
    let key: String = p.one("SELECT object_key FROM documents.attachment").await;
    p.app.files.put(&key, b"%PDF-1.7 y".to_vec()).await.unwrap();
    assert_eq!(p.staff.get(&format!("/v1/attachments/{file}/file")).await.status, 409);
    assert_eq!(p.post(&format!("/v1/attachments/{file}/remove"), json!({ "why": " " })).await.status, 422);
    assert_eq!(p.post(&format!("/v1/attachments/{file}/remove"), json!({ "why": "Added to the wrong person" })).await.status, 204);
    assert_eq!((papers().await, p.staff.get(&format!("/v1/attachments/{file}/file")).await.status.as_u16()), (json!([]), 404));
}

/// A contract everybody signs, at the club memberships are changed in.
async fn contracts(c: &Club) -> (Place, Uuid) {
    let of = |id: &str| id.parse::<Uuid>().unwrap();
    let staff = with_key(&c.app, ALLOWED).await;
    let p = Place { app: c.app.clone(), staff, club: of(NORTH), other_club: of(SOUTH), desk: Uuid::nil(), plan: of(SOLO), ada: of(ADA), leo: of(DOT) };
    let contract =
        p.template("contract", "{{plan}} at {{price}} for {{first_name}}", "{{full_name}} pays {{price}} a month from {{starts_on}}.", json!([])).await;
    asks(&p, contract, json!({})).await;
    (p, contract)
}

/// The paper this person is asked to sign, and the page it is on.
async fn to_sign(p: &Place, person: &str) -> (Client, Value) {
    let made = link(p, person.parse().unwrap(), json!({ "club_id": NORTH })).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let phone = holder(p, &made.body);
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    (phone, paper)
}

fn long(offset: i64) -> String {
    harbor::documents::long(day(offset).parse().unwrap())
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_contract_names_the_price_of_today_and_every_one_to_come(pool: PgPool) {
    let c = club::open(pool).await;
    let (p, _) = contracts(&c).await;
    let says = async |who: &str| to_sign(&p, who).await.1["body"].as_str().unwrap().to_string();
    let price = |minor: i64, more: Value| {
        let mut change = json!({ "kind": "price", "price_minor": minor, "price_reason": "staff_override" });
        change.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        change
    };

    // A price that begins next month is not added to the one of today, and not kept back either.
    let ada = c.old(SOLO, ADA, 7900, -40, None).await;
    assert_eq!(says(ADA).await, format!("Ada Moss pays 79.00 USD a month from {}.", long(-40)));
    c.made(&ada, price(8900, json!({ "on": day(20) }))).await;
    assert_eq!(says(ADA).await, format!("Ada Moss pays 79.00 USD (89.00 USD from {}) a month from {}.", long(20), long(-40)));

    // A price for a while ends, and then it is the usual one again.
    let ben = c.old(SOLO, BEN, 7900, -40, None).await;
    c.made(&ben, price(4900, json!({ "on": day(0), "until": day(9), "price_reason": "promotion" }))).await;
    assert_eq!(says(BEN).await, format!("Ben Moss pays 49.00 USD (79.00 USD from {}) a month from {}.", long(10), long(-40)));

    // One that begins later costs what it costs from its first day on.
    c.join(FAMILY, CAM, &[], 12).await;
    assert_eq!(says(CAM).await, format!("Cam Reed pays 129.00 USD a month from {}.", long(12)));

    // No price is not a price of nothing.
    sqlx::query("DELETE FROM memberships.membership_price_line WHERE membership_id IN (SELECT membership_id FROM memberships.membership_person WHERE person_id = $1::uuid)")
        .bind(EVE)
        .execute(&c.pool)
        .await
        .unwrap();
    assert!(says(EVE).await.starts_with("Eve Lund pays not recorded a month"), "nobody signs a gap");

    // A letter is filled in the same way.
    let letter = p.template("letter", "Your price", "You pay {{price}}.", json!([])).await;
    p.made("/v1/letter-rules", json!({ "event_type": "membership.state_changed:active", "template_id": letter })).await;
    p.app.run(Job::Route, None).await.unwrap();
    let mut tx = c.pool.begin().await.unwrap();
    let (nobody, membership) = (json!({}), ("membership", ada.parse().unwrap()));
    harbor::change::event(&mut tx, &nobody, "membership.state_changed", membership, 90, json!({ "to": "active" })).await.unwrap();
    tx.commit().await.unwrap();
    p.app.run(Job::Route, None).await.unwrap();
    assert_eq!(p.one::<String>("SELECT body FROM documents.document WHERE kind = 'letter'").await, format!("You pay 79.00 USD (89.00 USD from {}).", long(20)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_signed_stays_what_it_was(pool: PgPool) {
    let c = club::open(pool).await;
    let (p, contract) = contracts(&c).await;
    let ada = c.old(SOLO, ADA, 7900, -40, None).await;
    let (phone, before) = to_sign(&p, ADA).await;
    agrees(&phone).await;
    let price = |minor: i64, on: i64| json!({ "kind": "price", "price_minor": minor, "price_reason": "staff_override", "on": day(on) });

    // A price changed while the page was open: what is signed is what was read, or nothing is.
    c.made(&ada, price(8900, 0)).await;
    assert_eq!(phone.send("POST", "/v1/sign", Some(signature(&before, json!({})))).await.status, 409);
    let paper = phone.get("/v1/sign").await.body["papers"][0].clone();
    assert_eq!(paper["title"], "Solo at 89.00 USD for Ada");
    let signed = phone.send("POST", "/v1/sign", Some(signature(&paper, json!({})))).await;
    assert_eq!(signed.status, 200, "{}", signed.body);
    let kept = async || -> (String, String, String, String) {
        sqlx::query_as("SELECT title, body, text_sha256, file_sha256 FROM documents.document WHERE kind = 'contract'").fetch_one(&c.pool).await.unwrap()
    };
    let (was, doc) = (kept().await, p.one::<Uuid>("SELECT id FROM documents.document WHERE kind = 'contract'").await);
    let file = p.staff.get(&format!("/v1/documents/{doc}/file")).await.bytes;
    assert_eq!((was.0.as_str(), was.1.contains("pays 89.00 USD a month"), &json!(was.2)), ("Solo at 89.00 USD for Ada", true, &paper["text_sha256"]));

    // Then the price, the name and the text of the contract all change.
    c.made(&ada, price(9900, 1)).await;
    sqlx::query("UPDATE people.person SET first_name = 'Adele' WHERE id = $1::uuid").bind(ADA).execute(&c.pool).await.unwrap();
    let path = format!("/v1/document-templates/{contract}");
    let saved = p.if_match(0, "PUT", &format!("{path}/draft"), json!({ "title": "New at {{price}}", "body": "{{price}}, and other words." })).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let out = p.if_match(1, "POST", &format!("{path}/publish"), json!({})).await;
    assert_eq!(out.status, 200, "{}", out.body);
    p.app.run(Job::Route, None).await.unwrap();
    p.app.run(Job::Keep, None).await.unwrap();

    assert_eq!(kept().await, was);
    assert_eq!(p.staff.get(&format!("/v1/documents/{doc}/file")).await.bytes, file, "the file is the one that was signed");
    let page = phone.get("/v1/sign").await.body["papers"][0].clone();
    assert_eq!((&page["title"], &page["body"], &page["text_sha256"]), (&paper["title"], &paper["body"], &paper["text_sha256"]));
}
