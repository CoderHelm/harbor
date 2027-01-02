//! A class that asks for a paper: whoever signed it books, and whoever has not is told what to sign.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{Duration, NaiveDate};
use common::desk::{Place, agrees, id, member, place};
use common::{Client, Reply, with_person};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

/// A club with a waiver, a family that is a member, and a class that asks for it.
struct Pool {
    p: Place,
    coach: Client,
    waiver: Uuid,
    swim: String,
}

fn today() -> NaiveDate {
    harbor::schedule::time::today(harbor::schedule::time::zone("America/New_York").unwrap())
}

impl Pool {
    async fn new(pool: PgPool) -> Self {
        let p = place(pool).await;
        member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
        let waiver = p.template("waiver", "Pool waiver", "I can swim.", json!([])).await;
        let coach = with_person(&p.app, &["schedule.read", "schedule.write", "bookings.write", "people.read", "documents.read", "documents.write"]).await;
        let mut pool = Self { p, coach, waiver, swim: String::new() };
        let group = id(&pool.made("/v1/activity-groups", json!({ "name": "Pool" })).await);
        // However it is written.
        let swim = json!({ "group_id": group, "kind": "class", "name": "Swim", "minutes": 60, "capacity": 10, "document_needed": "pool Waiver" });
        pool.swim = id(&pool.made("/v1/activities", swim).await).to_string();
        pool
    }
    async fn post(&self, path: &str, body: Value) -> Reply {
        let mut c = Client::new(&self.p.app);
        c.headers.clone_from(&self.coach.headers);
        c.with("idempotency-key", &Uuid::now_v7().to_string()).send("POST", path, Some(body)).await
    }
    async fn made(&self, path: &str, body: Value) -> Value {
        let r = self.post(path, body).await;
        assert!(r.status.is_success(), "{path}: {} {}", r.status, r.body);
        r.body
    }
    /// A class so many days from now.
    async fn class(&self, days: i64) -> Value {
        let starts = format!("{}T18:00", today() + Duration::days(days));
        self.made("/v1/schedule/sessions", json!({ "activity_id": self.swim, "club_id": self.p.club, "starts_local": starts, "publish": true })).await
    }
    async fn book(&self, class: &Value, who: Uuid) -> Reply {
        self.post("/v1/bookings", json!({ "session_id": class["id"], "person_id": who })).await
    }
    async fn books(&self, class: &Value, who: Uuid) {
        let r = self.book(class, who).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
    /// The class cannot be booked before these are signed, and the desk reads which.
    async fn asks(&self, class: &Value, who: Uuid, says: &str) {
        let r = self.book(class, who).await;
        assert_eq!((r.status.as_u16(), &r.body["type"], &r.body["detail"]), (422, &json!("sign_first"), &json!(says)), "{}", r.body);
        let looks = self.coach.get(&format!("/v1/bookings/check?session_id={}&person_id={who}", id(class))).await.body;
        assert_eq!(looks["refusals"], json!([{ "code": "document", "text": says, "staff_may": true }]));
    }
    fn before(&self, days: i64) -> Value {
        json!({ "before": { "activity_id": self.swim, "day": today() + Duration::days(days) } })
    }
    /// A signature from the system before, so many days ago.
    async fn signed(&self, who: Uuid, days: i64) {
        let paper = json!({ "person_id": who, "template_id": self.waiver, "signed_on": today() - Duration::days(days), "signed_name": "Ada Moss", "by_guardian": who == self.p.leo });
        let r = self.p.post("/v1/documents/signed-before", json!({ "club_id": self.p.club, "signed_in": "Old Desk", "papers": [paper] })).await;
        assert!(r.status == 200 && r.body["written"] == 1, "{}", r.body);
    }
    /// Signs on the screen at the desk whatever the link shows, and gives how many papers there were.
    async fn signs(&self, who: Uuid, more: Value) -> usize {
        let mut body = json!({ "address": "https://harbor.example.com", "club_id": self.p.club, "at_desk": true });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let link = self.p.made(&format!("/v1/people/{who}/sign-links"), body).await;
        let screen = Client::new(&self.p.app).with("x-harbor-link", link["url"].as_str().unwrap().split_once("/sign#").unwrap().1);
        agrees(&screen).await;
        let papers = screen.get("/v1/sign").await.body["papers"].as_array().unwrap().clone();
        for paper in &papers {
            let body = json!({ "person_id": paper["person_id"], "template_version_id": paper["template_version_id"], "text_sha256": paper["text_sha256"], "name": "Ada Moss", "agreed": true, "may_sign": true });
            let r = screen.send("POST", "/v1/sign", Some(body)).await;
            assert_eq!(r.status, 200, "{}", r.body);
        }
        papers.len()
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_signed_it_books_the_class(pool: PgPool) {
    let t = Pool::new(pool).await;
    t.p.asks_for(json!({ "template_id": t.waiver, "signer": "self", "stops_entry": false })).await;
    let class = t.class(3).await;
    assert_eq!(t.book(&class, t.p.ada).await.status, 422);
    // Both, as Ada signs for the child too.
    assert_eq!(t.signs(t.p.ada, json!({})).await, 2);
    t.books(&class, t.p.ada).await;
    t.books(&class, t.p.leo).await;
}

/// No rule asks for it. The class alone does, and the desk can have it signed.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_class_alone_asks_and_it_is_signed_at_the_desk(pool: PgPool) {
    let t = Pool::new(pool).await;
    let class = t.class(3).await;
    t.asks(&class, t.p.leo, "Leo still needs to sign: Pool waiver.").await;
    let plain = json!({ "address": "https://harbor.example.com", "club_id": t.p.club, "at_desk": true });
    assert_eq!(t.p.post(&format!("/v1/people/{}/sign-links", t.p.leo), plain).await.status, 409, "nobody asks for it but the class");
    // Ada signs for the child, and that is not a signature of her own.
    assert_eq!(t.signs(t.p.leo, t.before(3)).await, 1);
    t.books(&class, t.p.leo).await;
    t.asks(&class, t.p.ada, "Ada still needs to sign: Pool waiver.").await;
    let why = json!({ "session_id": class["id"], "person_id": t.p.ada, "reason": "Signed on paper" });
    assert_eq!(t.made("/v1/bookings", why).await["state"], "booked");

    // One that is taken back counts no more.
    let signed: Uuid = t.p.one("SELECT id FROM documents.document").await;
    assert_eq!(t.p.post(&format!("/v1/documents/{signed}/take-back"), json!({ "why": "Signed by somebody else" })).await.status, 204);
    t.asks(&t.class(4).await, t.p.leo, "Leo still needs to sign: Pool waiver.").await;
}

/// What a guardian signed counts until the child is grown up.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_grown_child_signs_again(pool: PgPool) {
    let t = Pool::new(pool).await;
    t.signed(t.p.leo, 20).await;
    t.books(&t.class(3).await, t.p.leo).await;
    sqlx::query("UPDATE people.person SET birth_date = '1999-01-02' WHERE id = $1").bind(t.p.leo).execute(&t.p.app.pool).await.unwrap();
    t.asks(&t.class(4).await, t.p.leo, "Leo still needs to sign: Pool waiver.").await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_ran_out_or_has_a_new_text_counts_as_the_rule_says(pool: PgPool) {
    let t = Pool::new(pool).await;
    for who in [t.p.ada, t.p.leo] {
        t.signed(who, 20).await;
    }
    // Without a rule it is signed once, whatever day the class is.
    t.books(&t.class(12).await, t.p.ada).await;
    let rule = t.p.asks_for(json!({ "template_id": t.waiver, "signer": "self", "stops_entry": false, "renew_months": 1 })).await;
    // It is good today and for the next class. It has run out by the one after that, and can be signed again now.
    t.books(&t.class(3).await, t.p.ada).await;
    let far = t.class(13).await;
    t.asks(&far, t.p.ada, "Ada still needs to sign: Pool waiver.").await;
    assert_eq!(t.signs(t.p.ada, t.before(13)).await, 1);
    t.books(&far, t.p.ada).await;

    let ended = t.p.signed_in().await.post(&format!("/v1/document-requirements/{}/end", id(&rule)), json!({})).await;
    assert_eq!(ended.status, 204, "{}", ended.body);
    t.books(&far, t.p.leo).await;
    let text = |words: &str| json!({ "title": "Pool waiver", "body": words, "questions": [] });
    let saved = t.p.if_match(0, "PUT", &format!("/v1/document-templates/{}/draft", t.waiver), text("I can swim well.")).await;
    assert!(saved.status.is_success(), "{}", saved.body);
    let live = t.p.if_match(1, "POST", &format!("/v1/document-templates/{}/publish", t.waiver), json!({})).await;
    assert_eq!(live.status, 200, "{}", live.body);
    // A new text asks nobody again, until a rule says that it does.
    t.books(&t.class(5).await, t.p.leo).await;
    t.p.asks_for(json!({ "template_id": t.waiver, "signer": "self", "stops_entry": false, "each_version": true })).await;
    t.asks(&t.class(6).await, t.p.leo, "Leo still needs to sign: Pool waiver.").await;
}

/// A rule for one activity asks before a booking, without a word in the class itself.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_rule_for_an_activity_is_asked_before_it_is_booked(pool: PgPool) {
    let t = Pool::new(pool).await;
    let rules = t.p.template("form", "Lane rules", "Keep to the right.", json!([])).await;
    t.p.asks_for(json!({ "template_id": rules, "signer": "self", "activity": "swim" })).await;
    t.signed(t.p.ada, 20).await;
    let class = t.class(3).await;
    t.asks(&class, t.p.ada, "Ada still needs to sign: Lane rules.").await;
    assert_eq!(t.signs(t.p.ada, t.before(3)).await, 1);
    t.books(&class, t.p.ada).await;
}

/// A class can only ask for a document that somebody can sign, and that one stays while a class asks for it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_asks_for_a_published_document(pool: PgPool) {
    let t = Pool::new(pool).await;
    let setup = t.coach.get("/v1/schedule/setup").await.body;
    assert_eq!(setup["documents"], json!(["Pool waiver"]));
    let mut form = setup["activities"][0].clone();
    form["document_needed"] = json!("Note from a doctor");
    let path = format!("/v1/activities/{}", t.swim);
    let change = async |version: i64, body: &Value| {
        let mut c = Client::new(&t.p.app);
        c.headers.clone_from(&t.coach.headers);
        c.with("if-match", &format!("\"{version}\"")).with("idempotency-key", &Uuid::now_v7().to_string()).send("PUT", &path, Some(body.clone())).await
    };
    let no = change(1, &form).await;
    assert_eq!((no.status.as_u16(), &no.body["field"]), (422, &json!("document_needed")), "{}", no.body);
    let retire = async || t.p.post(&format!("/v1/document-templates/{}/retire", t.waiver), json!({})).await.status;
    assert_eq!(retire().await, 409);

    // One that was written before names nothing that can be signed. Staff read so, and everything else can still be changed.
    sqlx::query("UPDATE bookings.activity SET document_needed = 'Note from a doctor'").execute(&t.p.app.pool).await.unwrap();
    form["capacity"] = json!(12);
    let changed = change(1, &form).await;
    assert_eq!((changed.status.as_u16(), &changed.body["document_needed"]), (200, &json!("Note from a doctor")), "{}", changed.body);
    let class = t.class(3).await;
    let r = t.book(&class, t.p.ada).await;
    let says = "This class asks for \"Note from a doctor\", and there is no published document with that name. Choose another one for the class.";
    assert_eq!((r.status.as_u16(), &r.body["type"], &r.body["detail"]), (422, &json!("invalid"), &json!(says)));
    form["document_needed"] = Value::Null;
    assert_eq!(change(2, &form).await.status, 200);
    t.books(&class, t.p.ada).await;
    assert_eq!(retire().await, 204);
}

/// A program asks on its first day, like a class.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_program_asks_before_somebody_is_enrolled(pool: PgPool) {
    let t = Pool::new(pool).await;
    let (first, last) = (today() + Duration::days(5), today() + Duration::days(32));
    let season = json!({ "club_id": t.p.club, "kind": "term", "name": "Spring", "starts_on": first, "ends_on": last, "state": "published" });
    let season = t.made("/v1/seasons", season).await;
    let program = json!({ "season_id": season["id"], "activity_id": t.swim, "name": "Splash", "capacity": 2, "waitlist_size": 2, "state": "published" });
    let path = format!("/v1/programs/{}/enrolments", id(&t.made("/v1/programs", program).await));
    let no = t.post(&path, json!({ "person_id": t.p.leo })).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (422, &json!("sign_first")), "{}", no.body);
    assert_eq!(t.signs(t.p.leo, t.before(5)).await, 1);
    assert_eq!(t.made(&path, json!({ "person_id": t.p.leo })).await["state"], "enrolled");
}
