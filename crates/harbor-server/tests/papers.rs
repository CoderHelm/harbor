//! Templates, signing, letters and files, on a real database.
#![allow(clippy::unwrap_used)]

mod common;

use common::desk::{Place, agrees, id, member, place};
use common::{Client, Reply};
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
    assert_eq!(r.status, 403, "a key for documents does not read health");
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
        [line("document.signed", "person"), line("document.opened", "key"), line("document.opened", "person"), line("health_answers.refused", "key")]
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
    assert_eq!(p.one::<String>("SELECT witnessed_by->>'name' FROM documents.document").await, "test");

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
