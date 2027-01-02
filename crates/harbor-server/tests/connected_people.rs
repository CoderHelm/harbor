//! People and memberships at a club that works in Harbor while another system still keeps them.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::front::{Front, followed_with, nobody_knows_yet};
use common::{A_NEW_KEY, Client, Reply, actor, folder, program, someone, with_person};
use harbor::connected::command::due;
use harbor::connected::quiet::no_money_open;
use harbor::imports::run_folder;
use harbor_core::acting::Call;
use harbor_core::acting::faults::{Fault, Other};
use harbor_core::acting::pretend::{Membership, Person, System};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PEOPLE: &str = "id,first_name,last_name,birth_date,home_club_id\nP1,Ada,Moss,1980-02-03,C1\nP2,Ben,Moss,2016-05-06,C1\n";

struct Club {
    f: Front,
    staff: Client,
    membership: Uuid,
    plan: Uuid,
}

/// Ada has a membership there and pays for it herself.
async fn club(pool: PgPool) -> Club {
    let f = followed_with(
        pool,
        &[
            ("people", PEOPLE),
            ("plans", "id,name,billing_cadence\nmonthly,One Club,monthly\n"),
            (
                "memberships",
                "id,payer_person_id,club_id,plan_id,state,starts_on,amount,currency,billed_through\nM1,P1,C1,monthly,active,2024-01-01,80.00,USD,2030-05-31\n",
            ),
            ("membership_people", "id,membership_id,person_id,role\nX1,M1,P1,holder\n"),
        ],
    )
    .await;
    let saved = f.save(0, &["memberships", "people"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let mut system = System::default();
    for id in ["P1", "P2"] {
        system.people.insert(id.into(), Person::default());
    }
    let starts_on = "2024-01-01".parse().unwrap();
    let one = Membership { person: "P1".into(), plan: "monthly".into(), starts_on, ends_on: None, frozen: None, mark: None, made_at: Default::default() };
    system.memberships.insert("M1".into(), one);
    system.prices.insert("monthly".into(), 8000);
    f.faults(system, &[]).await;
    let membership = sqlx::query_scalar("SELECT id FROM memberships.membership").fetch_one(&f.pool).await.unwrap();
    let plan = sqlx::query_scalar("SELECT id FROM catalog.plan").fetch_one(&f.pool).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "WITH i AS (INSERT INTO catalog.item (id, kind) VALUES (gen_random_uuid(), 'price') RETURNING id)
         INSERT INTO catalog.version (id, item_id, number, title, body, clubs, starts_on, origin, written_by, published_by)
         SELECT gen_random_uuid(), id, 1, 'One Club', '{{\"product\": \"{plan}\", \"amount\": {{\"amount_minor\": 8000, \"currency\": \"USD\"}}}}', '{{}}', '2024-01-01', 'import', '[]', '{{}}' FROM i",
        plan = plan
    )))
    .execute(&f.pool)
    .await
    .unwrap();
    let staff = with_person(&f.app, &["people.read", "people.write", "memberships.read", "memberships.sell", "memberships.write", "desk.use"])
        .await
        .with("idempotency-key", A_NEW_KEY);
    Club { f, staff, membership, plan }
}

impl Club {
    async fn with_version(&self, table: &str, id: Uuid) -> Client {
        let sql = format!("SELECT version FROM {table} WHERE id = $1");
        let version: i32 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(&self.f.pool).await.unwrap();
        Client { app: self.f.app.clone(), headers: self.staff.headers.clone() }.with("if-match", &format!("\"{version}\"")).with("idempotency-key", A_NEW_KEY)
    }
    async fn change(&self, what: Value) -> Reply {
        let mut body = json!({ "reason": "They asked at the desk" });
        body.as_object_mut().unwrap().extend(what.as_object().unwrap().clone());
        let path = format!("/v1/memberships/{}/changes", self.membership);
        self.with_version("memberships.membership", self.membership).await.send("POST", &path, Some(body)).await
    }
    async fn rename(&self, what: Value) -> Reply {
        self.with_version("people.person", self.f.ada).await.send("PATCH", &format!("/v1/people/{}", self.f.ada), Some(what)).await
    }
    fn sale(&self, person: Uuid) -> Value {
        json!({ "plan_id": self.plan, "club_id": self.f.club, "holder_id": person, "payer_id": person, "reason": "A friend is a member" })
    }
    /// Looks at the sale and makes it at the price that was shown.
    async fn sell(&self, person: Uuid) -> Reply {
        let mut ask = self.sale(person);
        ask["shown"] = self.staff.send("POST", "/v1/memberships/preview", Some(ask.clone())).await.body["plan_price"].clone();
        self.staff.send("POST", "/v1/memberships", Some(ask)).await
    }
    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"))).fetch_one(&self.f.pool).await.unwrap()
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_person_is_one_person_in_both_systems(pool: PgPool) {
    let c = club(pool).await;
    let ask = json!({ "first_name": " Cleo ", "last_name": "Hart", "birth_date": "1991-04-05", "email": "cleo@example.com", "home_club_id": c.f.club });
    let made = c.staff.send("POST", "/v1/people", Some(ask)).await;
    assert_eq!((made.status.as_u16(), &made.body["first_name"]), (201, &json!("Cleo")), "{}", made.body);
    let there = c.f.system().await.other.people;
    let (key, cleo) = there.iter().find(|(_, p)| p.details.first_name.as_deref() == Some("Cleo")).unwrap();
    assert_eq!(cleo.details.email.as_deref(), Some("cleo@example.com"));
    // The next update brings the same person.
    let people = format!("{PEOPLE}{key},Cleo,Hart,1991-04-05,C1\n");
    let done = run_folder(&c.f.app, &folder(&[("people", &people)]), "export", true, &actor()).await.unwrap();
    assert_eq!(done.state, "done", "{:?}", done.failure);
    assert_eq!(c.count("people.person").await, 3);
    let read = c.staff.get(&format!("/v1/people/{}", made.body["id"].as_str().unwrap())).await;
    assert_eq!(read.body["last_name"], "Hart");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_new_person_whose_answer_is_lost_is_found_and_not_made_again(pool: PgPool) {
    let c = club(pool).await;
    c.f.next(&[Fault::AnswerLost]).await;
    let ask = json!({ "first_name": "Cleo", "last_name": "Hart", "home_club_id": c.f.club });
    let open = c.staff.send("POST", "/v1/people", Some(ask)).await;
    assert_eq!((open.status.as_u16(), &open.body["state"]), (202, &json!("checking")), "{}", open.body);
    assert_eq!(c.count("people.person").await, 2, "nobody is here before it is known");
    c.f.pass(6).await;
    due(&program(&c.f.app).await).await.unwrap();
    assert_eq!((c.count("people.person").await, c.f.system().await.other.people.len()), (3, 3));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_name_is_changed_there_and_then_here(pool: PgPool) {
    let c = club(pool).await;
    let changed = c.rename(json!({ "last_name": "Reed" })).await;
    assert_eq!((changed.status.as_u16(), &changed.body["last_name"]), (200, &json!("Reed")), "{}", changed.body);
    assert_eq!(c.f.system().await.other.people["P1"].details.last_name.as_deref(), Some("Reed"));
    let same = c.rename(json!({ "last_name": "Reed" })).await;
    assert_eq!((same.status, c.count("platform.command").await), (axum::http::StatusCode::OK, 1), "nothing different is not asked for");
    let no = c.rename(json!({ "last_name": "Lund", "preferred_name": "Addie" })).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("not_possible_there")), "never half of it: {}", no.body);

    // Another name while the first one is being checked is not the same request.
    c.f.next(&[Fault::LostOnTheWay]).await;
    assert_eq!(c.rename(json!({ "last_name": "Lund" })).await.status, 202);
    let other = c.rename(json!({ "last_name": "Hale" })).await;
    assert_eq!((other.status.as_u16(), &other.body["type"]), (409, &json!("still_checking")), "{}", other.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_freeze_and_a_last_day_are_asked_for_there(pool: PgPool) {
    let c = club(pool).await;
    let (from, until) = (common::day(), common::day() + chrono::Days::new(20));
    let frozen = c.change(json!({ "kind": "freeze", "freeze_kind": "medical", "on": from, "until": until })).await;
    assert_eq!((frozen.status.as_u16(), &frozen.body["state"]), (202, &json!("done")), "{}", frozen.body);
    assert_eq!(frozen.body["detail"], "It is done in the other system, and shows here after the next update.");
    assert_eq!(c.f.system().await.other.memberships["M1"].frozen, Some((from, until)));
    assert_eq!(c.count("memberships.membership_freeze").await, 0, "the update brings it, so there is never a second one");
    // Staff see that it waits for an update, until one that was taken afterwards brings the freezes.
    let waits = async || c.staff.get("/v1/requests?open=true").await.body.as_array().unwrap().len();
    let update = async |files: &[(&str, &str)]| {
        let done = run_folder(&c.f.app, &folder(files), "export", false, &actor()).await.unwrap();
        assert_eq!(done.state, "done", "{:?}", done.failure);
    };
    let freezes = format!("id,membership_id,starts_on,ends_on\nF1,M1,{from},{until}\n");
    update(&[("people", PEOPLE)]).await;
    assert_eq!(waits().await, 1, "an update without the freezes says nothing about one");
    sqlx::query("UPDATE platform.command SET decided_at = decided_at + interval '1 hour'").execute(&c.f.pool).await.unwrap();
    update(&[("freezes", &freezes)]).await;
    assert_eq!(waits().await, 1, "these were taken before it was done");
    sqlx::query("UPDATE platform.command SET decided_at = decided_at - interval '1 hour'").execute(&c.f.pool).await.unwrap();
    update(&[("freezes", &freezes)]).await;
    assert_eq!((waits().await, c.count("memberships.membership_freeze").await), (0, 1));

    let last = common::day() + chrono::Days::new(40);
    let left = c.change(json!({ "kind": "cancel", "last_day": last })).await;
    assert_eq!((left.status.as_u16(), &left.body["state"]), (202, &json!("done")), "{}", left.body);
    assert_eq!(c.f.system().await.other.memberships["M1"].ends_on, Some(last));
    let here: Option<chrono::NaiveDate> =
        sqlx::query_scalar("SELECT ends_on FROM memberships.membership WHERE id = $1").bind(c.membership).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(here, Some(last));
    assert_eq!(c.count("memberships.membership_change").await, 0, "Harbor made no change of its own");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_the_other_system_cannot_be_told_is_refused_before_it_is_saved(pool: PgPool) {
    let c = club(pool).await;
    let path = format!("/v1/memberships/{}/changes/preview", c.membership);
    for (what, status, kind) in [
        (json!({ "kind": "price", "price_minor": 100, "price_reason": "staff_override" }), 409, "not_possible_there"),
        (json!({ "kind": "freeze", "freeze_kind": "medical", "fee_minor": 0, "until": common::day() + chrono::Days::new(20) }), 409, "not_possible_there"),
        (json!({ "kind": "cancel" }), 422, "invalid"),
    ] {
        let mut ask = what.clone();
        ask["reason"] = json!("They asked");
        let shown = c.staff.send("POST", &path, Some(ask)).await;
        let made = c.change(what).await;
        assert_eq!((shown.status.as_u16(), made.status.as_u16()), (status, status), "{} {}", shown.body, made.body);
        assert_eq!((&shown.body["type"], &made.body["type"]), (&json!(kind), &json!(kind)));
    }
    let shown = c.staff.send("POST", &path, Some(json!({ "kind": "cancel", "last_day": common::day() + chrono::Days::new(40) }))).await;
    assert_eq!(shown.status, 200, "{}", shown.body);
    assert_eq!(
        shown.body["current_system"],
        "Harbour Cloud decides about this and may charge a fee for ending this membership. Check the cost there before you go on."
    );
    let freeze = json!({ "kind": "freeze", "freeze_kind": "medical", "until": common::day() + chrono::Days::new(20), "reason": "They asked" });
    let shown = c.staff.send("POST", &path, Some(freeze)).await;
    assert!(shown.body["current_system"].as_str().unwrap().contains("may charge a fee for this freeze"), "{}", shown.body);
    assert_eq!((c.count("platform.command").await, Other::changes(&c.f.system().await.other)), (0, 0), "looking asks for nothing");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_is_sold_there_at_the_price_that_was_shown(pool: PgPool) {
    let c = club(pool).await;
    let sold = c.sell(c.f.ada).await;
    assert_eq!((sold.status.as_u16(), &sold.body["state"]), (202, &json!("done")), "{}", sold.body);
    assert_eq!((c.f.system().await.other.memberships.len(), c.count("memberships.membership").await), (2, 1), "it comes with the next update");

    let mut dearer = c.f.system().await.other;
    dearer.prices.insert("monthly".into(), 9000);
    c.f.faults(dearer, &[]).await;
    let no = c.sell(c.f.ada).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("changed_meanwhile")), "nobody pays what nobody was shown: {}", no.body);

    let mut cheaper = c.sale(c.f.ada);
    cheaper["price_minor"] = json!(100);
    cheaper["price_reason"] = json!("staff_override");
    let no = c.staff.send("POST", "/v1/memberships", Some(cheaper)).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("not_possible_there")), "{}", no.body);
    assert_eq!(c.f.system().await.other.memberships.len(), 2);
}

/// This database was put back to an older day, and the sale came after it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_that_only_the_other_system_knows_is_not_sold_again(pool: PgPool) {
    let c = club(pool).await;
    let mark = Uuid::now_v7();
    let mut there = c.f.system().await.other;
    let sale = json!({ "person": "P1", "plan": "monthly", "starts_on": common::day(), "price": there.prices["monthly"], "note": mark });
    assert_eq!(there.answer(&Call::json("/memberships/new", &sale, true), chrono::Utc::now()).status, 200);
    c.f.faults(there, &[]).await;
    let no = c.sell(c.f.ada).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("changed_meanwhile")), "{}", no.body);
    assert!(no.body["detail"].as_str().unwrap().contains("A membership was sold there"), "{}", no.body);
    assert_eq!(c.f.system().await.other.memberships.len(), 2, "it is there once, beside the one from before");
    let found: (String, String) = sqlx::query_as("SELECT kind, state FROM platform.command WHERE id = $1").bind(mark).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(found, ("join".to_string(), "done".to_string()));
}

/// Harbor itself fails after it was sent. Nobody hears that nothing was done.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_was_sent_about_people_and_memberships_is_never_told_as_nothing_done(pool: PgPool) {
    let c = club(pool).await;
    c.f.fail_after_sending().await;
    let cleo = json!({ "first_name": "Cleo", "last_name": "Hart", "home_club_id": c.f.club });
    nobody_knows_yet("a new person", &c.staff.send("POST", "/v1/people", Some(cleo)).await);
    nobody_knows_yet("a new name", &c.rename(json!({ "last_name": "Reed" })).await);
    let last = common::day() + chrono::Duration::days(60);
    nobody_knows_yet("a cancelled membership", &c.change(json!({ "kind": "cancel", "last_day": last })).await);
}

/// The same for somebody new, who has nothing open about money.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_whose_sale_was_sent_is_never_told_as_not_sold(pool: PgPool) {
    let c = club(pool).await;
    c.f.fail_after_sending().await;
    nobody_knows_yet("a sale", &c.sell(c.f.ada).await);
}

/// Asks to end Ada's membership in 40 days, at a club whose key may not do that there.
async fn may_not_end(c: &Club) -> (Reply, chrono::NaiveDate) {
    let mut system = c.f.system().await.other;
    system.lacks = vec!["End memberships".into()];
    c.f.faults(system, &[]).await;
    let last = common::day() + chrono::Days::new(40);
    (c.change(json!({ "kind": "cancel", "last_day": last })).await, last)
}

impl Club {
    /// What staff see that needs attention.
    async fn waiting(&self) -> Vec<Value> {
        self.f.boss.get("/v1/requests?open=true").await.body.as_array().unwrap().clone()
    }
    /// A person at the desk, who signed in a moment ago, says how a request ended.
    async fn says(&self, path: &str, body: Option<Value>) -> Reply {
        someone(&self.f.app, &["desk.use", "memberships.write"]).await.send("POST", path, body).await
    }
    async fn last_day_here(&self) -> Option<chrono::NaiveDate> {
        sqlx::query_scalar("SELECT ends_on FROM memberships.membership WHERE id = $1").bind(self.membership).fetch_one(&self.f.pool).await.unwrap()
    }
    /// Somebody ends it in the other system itself.
    async fn ends_there(&self, last: chrono::NaiveDate) {
        let mut system = self.f.system().await.other;
        system.memberships.get_mut("M1").unwrap().ends_on = Some(last);
        self.f.faults(system, &[]).await;
    }
    async fn days_pass(&self, days: i32) {
        self.f.pass(days * 86_400).await;
        due(&program(&self.f.app).await).await.unwrap();
    }
}

/// The other system goes on charging. So nobody is told that it ended, and somebody works through it until it has.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_harbor_may_not_end_there_stays_on_the_list_until_it_has_ended(pool: PgPool) {
    let c = club(pool).await;
    let limits = async || {
        let front = harbor::connected::setting::front(&mut c.f.pool.acquire().await.unwrap(), c.f.club).await.unwrap();
        front.unknown.join(" ")
    };
    assert!(limits().await.contains("Harbor only learns whether it may end memberships there when it first tries."));
    let (no, last) = may_not_end(&c).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("no_right_there")), "{}", no.body);
    assert!(limits().await.contains("Harbor has no right to end memberships there."));
    assert!(no.body["detail"].as_str().unwrap().contains("This has to be ended in the other system too"), "{}", no.body);
    assert_eq!((c.last_day_here().await, c.f.system().await.other.memberships["M1"].ends_on), (None, None), "it does not look done");

    let all = c.waiting().await;
    assert_eq!(all.len(), 1, "whoever asked has read it, and it still has to be done: {all:?}");
    assert_eq!((&all[0]["what"], &all[0]["to_end_there"]), (&json!("cancel_membership"), &json!(true)));
    let told = c.says(&format!("/v1/requests/{}/told", all[0]["id"].as_str().unwrap()), None).await;
    assert_eq!((told.status.as_u16(), c.waiting().await.len()), (200, 1), "telling somebody ends nothing there: {}", told.body);

    let no = no_money_open(&mut c.f.pool.acquire().await.unwrap(), c.f.club, None).await;
    assert!(no.is_err(), "Harbor does not take over a member who has left");

    // Harbor looks there every day, also long after.
    for days in [1, 1, 90] {
        c.days_pass(days).await;
        let all = c.waiting().await;
        assert_eq!((all.len(), &all[0]["next_charge_minor"], &all[0]["currency"]), (1, &json!(8000), &json!("USD")), "{all:?}");
        assert!(all[0]["next_charge_on"].is_string(), "{all:?}");
    }
    c.ends_there(last).await;
    assert_eq!(c.waiting().await.len(), 1);
    c.days_pass(1).await;
    assert_eq!((c.waiting().await.len(), c.last_day_here().await), (0, Some(last)), "it has a last day there, so nobody has to do anything");
    assert_eq!(Other::changes(&c.f.system().await.other), 0, "Harbor only looked");
    let written: i64 =
        sqlx::query_scalar("SELECT count(*) FROM platform.audit_log WHERE action = 'cancel_membership.ended_there'").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(written, 1);
}

/// A club that is not reached says nothing about the membership, and asking again is no second item.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_that_never_came_ends_no_such_item(pool: PgPool) {
    let c = club(pool).await;
    may_not_end(&c).await;
    may_not_end(&c).await;
    assert_eq!(c.waiting().await.len(), 1, "it has to be ended once");
    c.f.next(&[Fault::Down]).await;
    c.days_pass(1).await;
    assert_eq!(c.waiting().await.len(), 1);
    // The club gave Harbor the right in between, so it can do it after all.
    let mut system = c.f.system().await.other;
    system.lacks.clear();
    c.f.faults(system, &[]).await;
    let last = common::day() + chrono::Days::new(50);
    let done = c.change(json!({ "kind": "cancel", "last_day": last })).await;
    assert_eq!((done.status.as_u16(), &done.body["state"]), (202, &json!("done")), "{}", done.body);
    assert_eq!((c.waiting().await.len(), c.last_day_here().await), (0, Some(last)));
}

/// A word is not enough while the other system shows that it goes on.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_records_an_end_that_is_not_there(pool: PgPool) {
    let c = club(pool).await;
    let (_, last) = may_not_end(&c).await;
    let path = format!("/v1/requests/{}/settle", c.waiting().await[0]["id"].as_str().unwrap());
    let no = c.says(&path, Some(json!({ "done": true, "note": "I ended it" }))).await;
    assert_eq!((no.status.as_u16(), c.waiting().await.len()), (409, 1), "{}", no.body);
    c.ends_there(last).await;
    let yes = c.says(&path, Some(json!({ "done": true, "note": "I ended it" }))).await;
    assert_eq!((yes.status.as_u16(), c.waiting().await.len(), c.last_day_here().await), (200, 0, Some(last)), "{}", yes.body);
}

/// Somebody can change their mind, and then nothing has to be done there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_that_goes_on_after_all_leaves_the_list(pool: PgPool) {
    let c = club(pool).await;
    may_not_end(&c).await;
    let path = format!("/v1/requests/{}/settle", c.waiting().await[0]["id"].as_str().unwrap());
    let kept = c.says(&path, Some(json!({ "done": false, "note": "Ada stays" }))).await;
    assert_eq!((kept.status.as_u16(), c.waiting().await.len(), c.last_day_here().await), (200, 0, None), "{}", kept.body);
}

/// Until somebody waits for what somebody else holds.
async fn waits(pool: &PgPool) {
    for _ in 0..200 {
        let now: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock')")
            .fetch_one(pool)
            .await
            .unwrap();
        if now {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("nobody waits");
}

/// The list and a new cancellation hear of the same last day at the same moment, and neither stops the other.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_end_that_is_heard_of_twice_at_once_is_written_down(pool: PgPool) {
    let c = club(pool).await;
    may_not_end(&c).await;
    // The daily look was a moment ago.
    due(&program(&c.f.app).await).await.unwrap();
    let old: Uuid = c.waiting().await[0]["id"].as_str().unwrap().parse().unwrap();
    let mut system = c.f.system().await.other;
    system.lacks.clear();
    c.f.faults(system, &[Fault::AnswerLost]).await;
    let last = common::day() + chrono::Days::new(50);
    let asked = c.change(json!({ "kind": "cancel", "last_day": last })).await;
    assert_eq!(c.f.system().await.other.memberships["M1"].ends_on, Some(last), "it was done there, and the answer was lost: {}", asked.body);
    c.f.pass(60).await;

    // The daily look holds its own request, and is about to write the last day down.
    let mut looks = c.f.pool.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM platform.command WHERE id = $1 FOR UPDATE").bind(old).execute(&mut *looks).await.unwrap();
    let works = program(&c.f.app).await;
    let found = tokio::spawn(async move { due(&works).await });
    waits(&c.f.pool).await;
    sqlx::query("SELECT set_config('harbor.follows', 'on', true)").execute(&mut *looks).await.unwrap();
    sqlx::query("UPDATE memberships.membership SET ends_on = $2 WHERE id = $1").bind(c.membership).bind(last).execute(&mut *looks).await.unwrap();
    sqlx::query("UPDATE platform.command SET to_end_there = false, look_at = NULL WHERE id = $1").bind(old).execute(&mut *looks).await.unwrap();
    looks.commit().await.unwrap();
    found.await.unwrap().unwrap();
    let states: Vec<(String, bool)> = sqlx::query_as("SELECT state, to_end_there FROM platform.command ORDER BY asked_at").fetch_all(&c.f.pool).await.unwrap();
    assert_eq!(states, [("refused".to_string(), false), ("done".to_string(), false)]);
    assert_eq!((c.waiting().await.len(), c.last_day_here().await), (0, Some(last)));
}
