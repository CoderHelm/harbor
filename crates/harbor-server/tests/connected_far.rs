//! A club whose current system stands somewhere else, from the press of a button to the answer over a real line.
#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{SubsecRound, TimeDelta, Utc};
use common::desk::no_photo;
use common::far::{self, BLIND, COUNTS, KEY, LOOK, NAMED, SLY, Stand, Trouble, UNSURE};
use common::front::{Front, by_the_data, copied_plan, followed_with, follows};
use common::{Client, Reply, program, with_person};
use harbor::app::{App, Job, Work};
use harbor::connected::command::due;
use harbor::connected::{Link, wire};
use harbor::files::Files;
use harbor::reader::carry::{self, Brought, Errand, What};
use harbor_core::acting::pretend::{Membership, Person, Session, System};
use harbor_core::acting::{Act, Ask, Came, Ended, Word};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Club {
    f: Front,
    far: Stand,
    staff: Client,
    keys: PathBuf,
    connection: Uuid,
    class: Uuid,
}

/// A club with one class, connected to a system behind a real line. Harbor calls it by itself.
async fn club(pool: PgPool) -> Club {
    let starts = (Utc::now() + TimeDelta::days(2)).trunc_subsecs(0);
    let sessions = format!("id,class_type_id,club_id,starts_at,capacity\nS1,T1,C1,{},1\n", starts.to_rfc3339());
    let mut f = followed_with(pool, &[("class_types", "id,name,minutes,capacity\nT1,Row,45,1\n"), ("class_sessions", &sessions)]).await;
    let mut system = System::default();
    system.people.insert("P1".into(), Person { card: Some("0042".into()), ..Person::default() });
    let one = Membership {
        person: "P1".into(),
        plan: "monthly".into(),
        starts_on: common::day(),
        ends_on: None,
        frozen: None,
        mark: None,
        made_at: Default::default(),
    };
    system.memberships.insert("M1".into(), one);
    system.sessions.insert("S1".into(), Session { places: 1, line: 0, starts_at: starts, opens_at: None });
    let far = far::stand(system).await;
    let connection = sqlx::query_scalar("UPDATE platform.app_connection SET connector = $1, settings = $2 RETURNING id")
        .bind(far::CODE)
        .bind(json!(far::settings()))
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let keys = tempfile::tempdir().unwrap().keep();
    far::keep_key(&keys, connection, far::CODE);
    f.app.reader = Some(std::sync::Arc::new(far.carrier(&keys)));
    let saved = f.save(0, &["classes"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let class = sqlx::query_scalar("SELECT id FROM bookings.session").fetch_one(&f.pool).await.unwrap();
    let staff = with_person(&f.app, &["bookings.write", "schedule.read", "people.read", "desk.use"]).await.with("x-forwarded-for", "192.0.2.44");
    Club { f, far, staff, keys, connection, class }
}

impl Club {
    async fn book(&self) -> Reply {
        self.staff.send("POST", "/v1/bookings", Some(json!({ "session_id": self.class, "person_id": self.f.ada, "or_wait": false }))).await
    }
    async fn cancel(&self, booking: &Value) -> Reply {
        self.staff.send("POST", &format!("/v1/bookings/{}/cancel", booking["id"].as_str().unwrap()), Some(json!({}))).await
    }
    async fn request(&self, asked: &Reply) -> Value {
        self.staff.get(&format!("/v1/requests/{}", asked.body["id"].as_str().unwrap())).await.body
    }
    async fn last_answer(&self) -> Value {
        let front = self.f.boss.get(&format!("/v1/clubs/{}/front", self.f.club)).await.body;
        front["areas"].as_array().unwrap().iter().find(|a| a["area"] == "classes").unwrap()["heard_at"].clone()
    }
    /// Connects the club to the same system through another connector.
    async fn through(&self, code: &str) {
        sqlx::query("UPDATE platform.app_connection SET connector = $1").bind(code).execute(&self.f.pool).await.unwrap();
        far::keep_key(&self.keys, self.connection, code);
    }
    /// A round of the worker, while the second function carries what it asks.
    async fn round(&self, files: &Files) {
        let works = program(&self.f.app).await;
        let mut looking = Box::pin(due(&works));
        loop {
            tokio::select! {
                done = &mut looking => return done.unwrap(),
                () = tokio::time::sleep(Duration::from_millis(20)) => carry_all(files, &self.far, &self.keys).await,
            }
        }
    }
    /// The same Harbor where another function calls out, as on AWS.
    fn behind_files(&mut self) -> Files {
        self.f.app.work = Work::Queue;
        self.f.app.reader = None;
        self.staff.app = self.f.app.clone();
        self.f.app.files.clone()
    }
}

/// The key of the connection is in no table of the database.
async fn key_is_nowhere(pool: &PgPool) {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT format('%I.%I', table_schema, table_name) FROM information_schema.tables WHERE table_type = 'BASE TABLE' AND table_schema NOT IN ('pg_catalog', 'information_schema')",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert!(tables.contains(&"platform.audit_log".to_string()) && tables.contains(&"platform.outbox_event".to_string()));
    for table in tables {
        let sql = format!("SELECT count(*) FROM {table} t WHERE t::text LIKE '%{KEY}%'");
        let found: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).fetch_one(pool).await.unwrap();
        assert_eq!(found, 0, "the key is in {table}");
    }
}

/// Takes every errand that waits to the function that calls out, twice at the same moment as a queue may.
async fn carry_all(files: &Files, far: &Stand, keys: &Path) {
    // One that is still being written has a name that begins with a dot.
    for key in files.list("reading/to-deliver").await.unwrap().into_iter().filter(|k| !k.contains("/.")) {
        let (one, two) = (far.carrier(keys), far.carrier(keys));
        let (one, two) = tokio::join!(one.carry_file(files, &key), two.carry_file(files, &key));
        one.unwrap();
        two.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_is_booked_and_cancelled_over_a_real_line(pool: PgPool) {
    let c = club(pool).await;
    let made = c.book().await;
    assert_eq!((made.status.as_u16(), &made.body["state"]), (201, &json!("booked")), "{}", made.body);
    assert_eq!(c.far.bookings(), ["P1 booked"]);
    let full = c.book().await;
    assert_eq!(full.status, 409, "its refusal comes back as well: {}", full.body);
    let gone = c.cancel(&made.body).await;
    assert_eq!((gone.status.as_u16(), &gone.body["state"]), (200, &json!("cancelled")), "{}", gone.body);
    assert_eq!(c.far.bookings(), ["P1 cancelled"]);
    assert!(c.last_answer().await.is_string());

    // Only Harbor's own key says there who asks. Nothing says from where, or how somebody is signed in here.
    let harbors = c.staff.headers.iter().find(|h| h.0 == "cookie").unwrap().1.clone();
    for call in c.far.heard() {
        let lower = call.to_ascii_lowercase();
        assert!(call.contains(&format!("authorization: Bearer {KEY}")) && !call.contains(&harbors), "{call}");
        assert!(!lower.contains("x-forwarded") && !lower.contains("192.0.2.44") && !lower.contains("cookie:"), "{call}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_answer_lost_on_a_real_line_is_one_booking(pool: PgPool) {
    let c = club(pool).await;
    c.far.next.lock().unwrap().push_back(Trouble::AnswerLost);
    let first = c.book().await;
    assert_eq!((first.status.as_u16(), &first.body["state"]), (202, &json!("checking")), "{}", first.body);
    let again = c.book().await;
    assert_eq!((again.status.as_u16(), &again.body["id"]), (202, &first.body["id"]), "somebody else presses as well");
    c.f.pass(60).await;
    due(&program(&c.f.app).await).await.unwrap();
    assert_eq!(c.request(&first).await["state"], "done");
    assert_eq!((c.far.bookings(), c.far.calls("/bookings/new")), (vec!["P1 booked".to_string()], 1), "it was asked for once");
    let here: i64 = sqlx::query_scalar("SELECT count(*) FROM bookings.booking").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(here, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_system_that_sends_harbor_elsewhere_is_not_followed(pool: PgPool) {
    let c = club(pool).await;
    c.far.next.lock().unwrap().push_back(Trouble::Elsewhere);
    let asked = c.book().await;
    assert_eq!(asked.status, 202, "nobody knows what it did before it said that: {}", asked.body);
    // It is looked for only as long as it could still arrive. After that it is certain.
    c.f.pass(30).await;
    due(&program(&c.f.app).await).await.unwrap();
    assert_eq!(c.request(&asked).await["state"], "checking");
    c.f.pass(60).await;
    due(&program(&c.f.app).await).await.unwrap();
    assert_eq!(c.request(&asked).await["state"], "refused");
    assert_eq!((c.far.calls("/bookings/new"), c.far.bookings().len()), (1, 0));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_system_that_is_gone_refuses_at_once_and_its_last_answer_stands_still(pool: PgPool) {
    let mut c = club(pool).await;
    let mut gone = c.far.clone();
    let nobody = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
    gone.near.iter_mut().for_each(|n| n.at = nobody);
    c.f.app.reader = Some(std::sync::Arc::new(gone.carrier(&c.keys)));
    c.staff.app = c.f.app.clone();
    let no = c.book().await;
    assert_eq!((no.status.as_u16(), no.body["detail"].as_str().unwrap()), (503, "This was not done. Please try again."), "{}", no.body);
    assert_eq!(c.last_answer().await, Value::Null, "nothing answered");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_key_of_a_connection_is_never_written_down(pool: PgPool) {
    let c = club(pool).await;
    c.far.next.lock().unwrap().push_back(Trouble::Echo);
    let no = c.book().await;
    assert_eq!((no.status.as_u16(), no.body["detail"].as_str().unwrap()), (409, "No, (hidden)."), "{}", no.body);
    key_is_nowhere(&c.f.pool).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_second_function_carries_a_booking_once_however_often_it_is_told(pool: PgPool) {
    let mut c = club(pool).await;
    let files = c.behind_files();
    let working = tokio::spawn({
        let (files, far, keys) = (files.clone(), c.far.clone(), c.keys.clone());
        async move {
            loop {
                carry_all(&files, &far, &keys).await;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    });
    let made = c.book().await;
    assert_eq!((made.status.as_u16(), &made.body["state"]), (201, &json!("booked")), "{}", made.body);
    let gone = c.cancel(&made.body).await;
    assert_eq!((gone.status.as_u16(), &gone.body["state"]), (200, &json!("cancelled")), "{}", gone.body);
    working.abort();
    assert_eq!((c.far.calls("/bookings/new"), c.far.calls("/bookings/cancel")), (1, 1));
    for folder in ["reading/to-deliver", "reading/replies"] {
        assert_eq!(files.list(folder).await.unwrap(), Vec::<String>::new(), "nothing is left in {folder}");
    }
    key_is_nowhere(&c.f.pool).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_errand_that_waited_too_long_is_not_sent_and_that_is_certain(pool: PgPool) {
    let mut c = club(pool).await;
    let files = c.behind_files();
    let asked = c.book().await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    let id: Uuid = asked.body["id"].as_str().unwrap().parse().unwrap();
    let until = Instant::now() + Duration::from_secs(25);
    let state = async || -> String { sqlx::query_scalar("SELECT state FROM platform.command WHERE id = $1").bind(id).fetch_one(&c.f.pool).await.unwrap() };
    while state().await != "not_known" {
        assert!(Instant::now() < until, "it still waits");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    // The function comes to it only now.
    carry_all(&files, &c.far, &c.keys).await;
    assert_eq!(c.far.heard().len(), 0, "nothing was sent");
    let mut told = false;
    for job in files.list("jobs").await.unwrap() {
        told |= serde_json::from_slice::<Job>(&files.get(&job).await.unwrap().unwrap()).unwrap() == Job::Carried(id);
    }
    assert!(told, "the worker is told that there is a reply");
    program(&c.f.app).await.run(Job::Carried(id), None).await.unwrap();
    assert_eq!(state().await, "refused");
    assert_eq!(files.list("reading/replies").await.unwrap(), Vec::<String>::new());
}

/// The function stops after its mark, before or after it has sent the request. Then the queue hands it over again.
async fn stops_halfway(pool: PgPool, sent: bool) {
    let mut c = club(pool).await;
    let files = c.behind_files();
    if sent {
        c.far.next.lock().unwrap().push_back(Trouble::Silent);
    }
    let (asked, stopped) = tokio::join!(c.book(), async {
        let key = loop {
            match files.list("reading/to-deliver").await.unwrap().into_iter().find(|k| !k.contains("/.")) {
                Some(key) => break key,
                None => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        };
        if sent {
            // It is ended while it waits for the answer.
            let working = tokio::spawn({
                let (files, carrier, key) = (files.clone(), c.far.carrier(&c.keys), key.clone());
                async move { carrier.carry_file(&files, &key).await }
            });
            while c.far.bookings().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            working.abort();
            assert!(working.await.unwrap_err().is_cancelled());
        } else {
            // It wrote its mark, and got no further.
            let id = key.trim_start_matches("reading/to-deliver/").trim_end_matches(".json");
            assert!(files.put_new(&format!("reading/started/{id}"), Vec::new()).await.unwrap());
        }
        key
    });
    assert_eq!((asked.status.as_u16(), &asked.body["state"]), (202, &json!("checking")), "{}", asked.body);
    // The queue hands it over again.
    assert!(files.get(&stopped).await.unwrap().is_some());
    carry_all(&files, &c.far, &c.keys).await;
    assert_eq!((c.far.calls("/bookings/new"), files.get(&stopped).await.unwrap()), (usize::from(sent), None));
    c.f.pass(120).await;
    c.round(&files).await;
    let ended = c.request(&asked).await;
    assert_eq!(ended["state"], if sent { "done" } else { "refused" }, "{ended}");
    assert_eq!((c.far.calls("/bookings/new"), c.far.bookings().len()), (usize::from(sent), usize::from(sent)));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_stop_between_the_mark_and_the_sending_is_looked_up(pool: PgPool) {
    stops_halfway(pool, false).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_stop_between_the_sending_and_the_answer_is_looked_up(pool: PgPool) {
    stops_halfway(pool, true).await;
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_are_told_what_to_look_at_when_harbor_cannot_look(pool: PgPool) {
    let c = club(pool).await;
    c.through(BLIND).await;
    c.far.next.lock().unwrap().push_back(Trouble::AnswerLost);
    let asked = c.book().await;
    assert_eq!(asked.status, 202, "{}", asked.body);
    for _ in 0..3 {
        c.f.pass(86_400).await;
        due(&program(&c.f.app).await).await.unwrap();
    }
    let waits = c.request(&asked).await;
    assert_eq!((&waits["state"], &waits["by_hand"]), (&json!("checking"), &json!(LOOK)), "{waits}");
    assert_eq!(c.far.heard().len(), 1, "it was sent once, and no look-up was made up");
}

fn errand(connection: Uuid, connector: &str, what: What) -> Errand {
    let id = Uuid::now_v7();
    let (asked_at, until) = (Utc::now(), Utc::now() + TimeDelta::seconds(10));
    Errand { id, connection, connector: connector.into(), settings: far::settings(), time_zone: "America/New_York".into(), mark: id, what, asked_at, until }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_call_that_is_not_on_the_list_or_takes_money_never_leaves(pool: PgPool) {
    let c = club(pool).await;
    far::keep_key(&c.keys, c.connection, SLY);
    let carrier = c.far.carrier(&c.keys);
    let book = Act::Book { person: "P1".into(), session: "S1".into(), or_wait: false };
    let cancel = Act::CancelBooking { booking: "B1".into(), person: "P1".into(), session: "S1".into() };
    let pay = Act::Pay { person: "P1".into(), amount_minor: 100, currency: "USD".into() };
    let join = Act::Join { person: "P1".into(), plan: "gold".into(), starts_on: common::day(), price_minor: 100, currency: "USD".into() };
    for act in [book, cancel, pay.clone(), join.clone()] {
        let said = carrier.carry(&errand(c.connection, SLY, What::Act(act.clone()))).await;
        assert!(matches!(said, Brought::Act(Ended::NotReached(_))), "{act:?}: {said:?}");
    }
    let said = carrier.carry(&errand(c.connection, SLY, What::Ask(Ask::Rights))).await;
    assert!(matches!(said, Brought::Ask(Ended::NotReached(_))), "{said:?}");
    far::keep_key(&c.keys, c.connection, far::CODE);
    for act in [pay, join] {
        let said = carrier.carry(&errand(c.connection, far::CODE, What::Act(act))).await;
        assert!(matches!(said, Brought::Act(Ended::NotReached(_))), "its connector lists it, and it is not made: {said:?}");
    }
    assert_eq!(c.far.heard(), Vec::<String>::new());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_errand_of_one_team_opens_no_key_of_another(pool: PgPool) {
    let c = club(pool).await;
    let files: &Files = &c.f.app.files;
    let (theirs, other) = (Uuid::now_v7(), Uuid::now_v7());
    far::keep_key(&c.keys.join("teams").join(theirs.to_string()), c.connection, far::CODE);
    for (team, reached) in [(theirs, true), (other, false)] {
        let it = errand(c.connection, far::CODE, What::Act(Act::Book { person: "P1".into(), session: "S1".into(), or_wait: false }));
        let key = format!("reading/to-deliver/{team}/{}.json", it.id);
        files.put(&key, serde_json::to_vec(&it).unwrap()).await.unwrap();
        c.far.carrier(&c.keys).carry_file(files, &key).await.unwrap();
        let said: Brought = serde_json::from_slice(&files.get(&format!("reading/replies/{team}/{}.json", it.id)).await.unwrap().unwrap()).unwrap();
        assert_eq!(matches!(said, Brought::Act(Ended::Said(Came::Done(_)))), reached, "{said:?}");
        assert_eq!(carry::reply_to(files, it.id).await.unwrap(), None, "the reply is in the team's own place");
    }
    assert_eq!(c.far.calls("/bookings/new"), 1);
}

async fn who(app: &App, link: &Link, text: &str) -> Ended<Word> {
    wire::ask(app, link, &Ask::WhoHas { text: text.into(), had_by: None }, Duration::from_secs(3)).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_slow_system_holds_up_only_its_own_clubs(pool: PgPool) {
    let c = club(pool).await;
    let slow = c.f.link().await;
    let connection: Uuid = sqlx::query_scalar(
        "WITH f AS (INSERT INTO platform.feed (id, source) VALUES (gen_random_uuid(), 'second') RETURNING id)
         INSERT INTO platform.app_connection (id, feed_id, connector) SELECT gen_random_uuid(), id, $1 FROM f RETURNING id",
    )
    .bind(far::CODE)
    .fetch_one(&c.f.pool)
    .await
    .unwrap();
    far::keep_key(&c.keys, connection, far::CODE);
    let club: Uuid = sqlx::query_scalar(
        "INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), 'Tidewater South', 'America/New_York', 'USD', 'US') RETURNING id",
    )
    .fetch_one(&c.f.pool)
    .await
    .unwrap();
    let quick = Link { connection, club, ..slow.clone() };
    let held = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM platform.connected_call WHERE connection_id = $1 AND until > now()")
            .bind(slow.connection)
            .fetch_one(&c.f.pool)
            .await
            .unwrap()
    };
    let mut waiting = tokio::task::JoinSet::new();
    for n in 0..30 {
        let (app, slow) = (c.f.app.clone(), slow.clone());
        waiting.spawn(async move { who(&app, &slow, &format!("SLOW {n}")).await });
    }
    let began = Instant::now();
    while c.far.most() < 12 && began.elapsed() < Duration::from_secs(2) {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!((held().await, c.far.most()), (12, 12), "the slow system has every one of its places");
    let began = Instant::now();
    assert_eq!(who(&c.f.app, &quick, "0042").await, Ended::Said(Word::Person(Some("P1".into()))));
    assert!(began.elapsed() < Duration::from_millis(900), "the other connection answers while the first is busy: {:?}", began.elapsed());
    assert_eq!(held().await, 12, "none of its places became free before the other club had its answer");
    let mut turned_away = 0;
    while let Some(ended) = waiting.join_next().await {
        turned_away += usize::from(matches!(ended.unwrap(), Ended::NotReached(why) if why.starts_with("Too many requests")));
    }
    assert!(turned_away >= 18, "with no place free nobody stands waiting: {turned_away}");
    // Whoever gave up has given its place back.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (taken, began) = (held().await, Instant::now());
    assert_eq!(who(&c.f.app, &slow, "0042").await, Ended::Said(Word::Person(Some("P1".into()))), "{taken} places taken, {:?}", began.elapsed());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn no_answer_in_its_time_is_being_checked_and_found_later(pool: PgPool) {
    let c = club(pool).await;
    // Slower than one call may take. It is done there all the same.
    c.far.system.lock().unwrap().sessions.insert("S1 SLOW".into(), Session { places: 1, line: 0, starts_at: Utc::now() + TimeDelta::days(2), opens_at: None });
    let act = Act::Book { person: "P1".into(), session: "S1 SLOW".into(), or_wait: false };
    let short = Errand { until: Utc::now() + TimeDelta::milliseconds(700), ..errand(c.connection, far::CODE, What::Act(act)) };
    let said = c.f.app.reader.clone().unwrap().carry(&short).await;
    assert!(matches!(said, Brought::Act(Ended::NotKnown(_))), "{said:?}");
}

/// Ada at the desk with her card, and what may be missing among the visits there.
async fn let_in(c: &Club) -> Vec<(String, i64)> {
    let got = c.staff.send("POST", "/v1/desk/scan", Some(json!({ "club_id": c.f.club, "text": "0042" }))).await;
    assert_eq!((got.status.as_u16(), &got.body["entry"]["let_in"]), (200, &json!(true)), "{}", got.body);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let front = c.f.boss.get(&format!("/v1/clubs/{}/front", c.f.club)).await.body;
    front["visits_not_sent"].as_array().unwrap().iter().map(|v| (v["why"].as_str().unwrap().into(), v["count"].as_i64().unwrap())).collect()
}

async fn at_the_door(pool: PgPool, code: &str) -> Club {
    let c = club(pool).await;
    c.through(code).await;
    let saved = c.f.save(1, &["access", "classes"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    by_the_data(&c.f).await;
    copied_plan(&c.f).await;
    follows(&c.f, "INSERT INTO people.person_external_ref (id, person_id, system, value) VALUES (gen_random_uuid(), '{ada}', 'card', '0042')").await;
    c
}

#[sqlx::test]
async fn where_asking_is_no_visit_harbor_sends_it(pool: PgPool) {
    let c = at_the_door(pool, far::CODE).await;
    assert_eq!(let_in(&c).await, []);
    assert_eq!(c.far.system.lock().unwrap().visits.len(), 1);
}

#[sqlx::test]
async fn where_asking_is_a_visit_nothing_is_sent_or_missing(pool: PgPool) {
    let c = at_the_door(pool, COUNTS).await;
    assert_eq!(let_in(&c).await, []);
    assert_eq!(c.far.system.lock().unwrap().visits.len(), 0);
}

#[sqlx::test]
async fn where_nobody_knows_whether_asking_is_a_visit_staff_see_how_many_may_be_missing(pool: PgPool) {
    let c = at_the_door(pool, UNSURE).await;
    assert_eq!(let_in(&c).await, [("not_known".to_string(), 1)]);
    assert_eq!(c.far.system.lock().unwrap().visits.len(), 0, "it could be a second one");
}

#[sqlx::test]
async fn a_visit_by_the_copy_is_shown_where_harbor_must_not_send_it(pool: PgPool) {
    let c = at_the_door(pool, COUNTS).await;
    sqlx::query("UPDATE platform.connected SET quiet_until = now() + interval '1 hour'").execute(&c.f.pool).await.unwrap();
    assert_eq!(let_in(&c).await, [("not_asked".to_string(), 1)]);
}

/// A door that nobody watches, with this id in the other system.
async fn gate(c: &Club, name: &str, id_there: Option<&str>) -> (Uuid, Client) {
    let point: Uuid =
        sqlx::query_scalar("INSERT INTO access.point (id, club_id, name, kind, id_there) VALUES (gen_random_uuid(), $1, $2, 'door', $3) RETURNING id")
            .bind(c.f.club)
            .bind(name)
            .bind(id_there)
            .fetch_one(&c.f.pool)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO access.machine (id, club_id, point_id, name, kind, key_hash, paired_at) VALUES (gen_random_uuid(), $1, $2, $3, 'door', $4, now())",
    )
    .bind(c.f.club)
    .bind(point)
    .bind(name)
    .bind(harbor::auth::hash(&format!("hbm_{name}")))
    .execute(&c.f.pool)
    .await
    .unwrap();
    (point, Client::new(&c.f.app).with("x-harbor-machine", &format!("hbm_{name}")))
}

async fn at_gate(gate: &Client) -> (Value, Value) {
    let got = gate.send("POST", "/v1/machine/check", Some(json!({ "text": "0042" }))).await;
    assert_eq!(got.status, 200, "{}", got.body);
    (got.body["decision"]["allowed"].clone(), got.body["decision"]["reason"].clone())
}

#[sqlx::test]
async fn a_yes_for_one_door_opens_no_other(pool: PgPool) {
    let c = at_the_door(pool, NAMED).await;
    let ((_, front), (_, sauna)) = (gate(&c, "Front", Some("4r1")).await, gate(&c, "Sauna", Some("4r2")).await);
    assert_eq!(at_gate(&front).await.0, json!(true));
    c.far.system.lock().unwrap().memberships.clear();
    assert_eq!(at_gate(&front).await.0, json!(true), "the answer of a moment ago");
    assert_eq!(at_gate(&sauna).await, (json!(false), json!("refused_there")), "and that one was about another door");
}

#[sqlx::test]
async fn a_door_without_an_id_is_never_opened_by_the_copy_unless_the_club_chose_it(pool: PgPool) {
    let c = at_the_door(pool, NAMED).await;
    let (_, gate) = gate(&c, "Front", None).await;
    assert_eq!(at_gate(&gate).await, (json!(false), json!("ask_desk")));
    let ends = async || {
        let got = gate.get("/v1/machine/allow-list").await;
        assert_eq!(got.status, 200, "{}", got.body);
        sqlx::query_scalar::<_, bool>("SELECT list_until > now() FROM access.machine WHERE name = 'Front'").fetch_one(&c.f.pool).await.unwrap()
    };
    assert!(!ends().await, "also not while the door has no link");
    // Somebody of the club is at the desk, and reads what the answer goes by.
    let got = c.staff.send("POST", "/v1/desk/scan", Some(json!({ "club_id": c.f.club, "text": "0042" }))).await.body;
    assert_eq!((&got["entry"]["let_in"], &got["entry"]["reason"], &got["said"]["no_door_id"]), (&json!(false), &json!("ask_desk"), &json!(true)), "{got}");
    assert!(got["card"]["decision"]["words"].as_str().unwrap().starts_with("This desk is not linked to"), "{got}");
    let read = c.staff.get(&format!("/v1/desk/people/{}?club_id={}", c.f.ada, c.f.club)).await.body;
    assert_eq!((&read["decision"]["allowed"], &read["decision"]["reason"]), (&json!(false), &json!("ask_desk")), "also when they are found by name: {read}");
    // Only somebody who may make an exception lets them in, and with a reason.
    let entry = |note: Option<&str>| json!({ "club_id": c.f.club, "person_id": c.f.ada, "let_in": true, "note": note });
    assert_eq!(c.staff.send("POST", "/v1/desk/entries", Some(entry(Some("Known to us")))).await.status, 403);
    let may = common::with_person(&c.f.app, &["desk.use", "people.read", "memberships.except"]).await;
    assert_eq!(may.send("POST", "/v1/desk/entries", Some(entry(None))).await.status, 422);
    let made = may.send("POST", "/v1/desk/entries", Some(entry(Some("Known to us")))).await;
    assert_eq!((made.status.as_u16(), &made.body["overruled"]), (201, &json!(true)), "{}", made.body);
    assert_eq!(c.far.system.lock().unwrap().visits.len(), 0);
    let front = c.f.boss.get(&format!("/v1/clubs/{}/front", c.f.club)).await.body;
    assert_eq!((&front["doors"]["gates_without_id"], &front["visits_not_sent"][0]["why"]), (&json!(false), &json!("no_door_id")), "{front}");

    sqlx::query("UPDATE platform.connected SET gates_without_id = true").execute(&c.f.pool).await.unwrap();
    assert_eq!(at_gate(&gate).await, (json!(true), json!("without_answer")));
    assert!(ends().await);
}

#[sqlx::test]
async fn entry_is_not_connected_while_a_desk_has_no_id_there(pool: PgPool) {
    let c = club(pool).await;
    c.through(NAMED).await;
    gate(&c, "Sauna", None).await;
    sqlx::query("INSERT INTO access.point (id, club_id, name, kind) SELECT gen_random_uuid(), $1, n, 'desk' FROM unnest(ARRAY['Front desk', 'Pool desk']) n")
        .bind(c.f.club)
        .execute(&c.f.pool)
        .await
        .unwrap();
    let path = format!("/v1/clubs/{}/front", c.f.club);
    let front = async || c.f.boss.get(&path).await.body;
    let ids = async |given: &[(&str, &str)], areas: &[&str]| {
        let now = front().await;
        let of = |name: &str| now["places"].as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["point_id"].clone();
        let mut body = common::front::choice(areas);
        body["places"] = given.iter().map(|(name, id)| json!({ "point_id": of(name), "id_there": id })).collect();
        let boss = Client { app: c.f.app.clone(), headers: c.f.boss.headers.clone() }.with("if-match", &format!("\"{}\"", now["version"]));
        boss.send("PUT", &path, Some(body)).await
    };
    assert_eq!(front().await["needs_ids"], json!(true));
    let no = ids(&[], &["access"]).await;
    let words = no.body["detail"].as_str().unwrap_or_default().to_string();
    assert_eq!((no.status.as_u16(), &no.body["field"]), (422, &json!("places")), "{}", no.body);
    assert!(["Front desk", "Pool desk", "Sauna"].iter().all(|n| words.contains(n)), "{words}");
    let no = ids(&[("Front desk", "4r1")], &["access"]).await;
    let words = no.body["detail"].as_str().unwrap_or_default();
    assert!(no.status == 422 && words.contains("Pool desk") && !words.contains("Front desk"), "{}", no.body);
    // The ids can be typed in before, and other data does not wait for them.
    assert_eq!(ids(&[("Front desk", "4r1")], &["classes"]).await.status, 200);
    // The gate is still named, and stays closed.
    assert_eq!(ids(&[("Pool desk", "4r2")], &["access", "classes"]).await.status, 200);
    let taken = ids(&[("Pool desk", "")], &["access", "classes"]).await;
    assert_eq!(taken.status, 422, "no desk loses its id while entry is connected: {}", taken.body);
    sqlx::query("INSERT INTO access.point (id, club_id, name, kind) VALUES (gen_random_uuid(), $1, 'New desk', 'desk')")
        .bind(c.f.club)
        .execute(&c.f.pool)
        .await
        .unwrap();
    assert_eq!(ids(&[], &["access"]).await.status, 200, "a desk made later is in nobody's way");
}

#[sqlx::test]
async fn where_asking_is_a_visit_nobody_is_said_to_be_let_in_before_it_is_asked(pool: PgPool) {
    let c = at_the_door(pool, COUNTS).await;
    let read = c.staff.get(&format!("/v1/desk/people/{}?club_id={}", c.f.ada, c.f.club)).await.body;
    assert_eq!((&read["decision"]["allowed"], &read["decision"]["reason"]), (&json!(false), &json!("not_asked")), "{read}");
    let entry = json!({ "club_id": c.f.club, "person_id": c.f.ada, "let_in": true });
    let made = c.staff.send("POST", "/v1/desk/entries", Some(entry)).await;
    assert_eq!((made.status.as_u16(), &made.body["reason"]), (201, &json!("ok")), "it is asked now: {}", made.body);
}

#[sqlx::test]
async fn a_photo_costs_no_second_visit_where_asking_is_one(pool: PgPool) {
    let c = at_the_door(pool, COUNTS).await;
    no_photo(&c.f.pool, c.f.ada).await;
    let enters = |c: &Club| c.far.calls("/entry");
    let reason = async || c.staff.get(&format!("/v1/desk/people/{}?club_id={}", c.f.ada, c.f.club)).await.body["decision"]["reason"].clone();
    let enter =
        |photo: Value| c.staff.send("POST", "/v1/desk/entries", Some(json!({ "club_id": c.f.club, "person_id": c.f.ada, "let_in": true, "photo": photo })));
    assert_eq!((reason().await, enters(&c)), (json!("not_asked"), 0));
    let first = enter(Value::Null).await;
    assert_eq!((first.status.as_u16(), &first.body["field"]), (422, &json!("photo")), "{}", first.body);
    assert_eq!((reason().await, enters(&c)), (json!("photo"), 1), "it said yes, so now the photo is asked for");

    // The photo takes a few minutes, and its yes waits for them.
    sqlx::query("UPDATE access.asked SET asked_at = asked_at - interval '5 minutes'").execute(&c.f.pool).await.unwrap();
    let made = enter(json!("skipped")).await;
    assert_eq!((made.status.as_u16(), enters(&c)), (201, 1), "{}", made.body);
    let front = c.f.boss.get(&format!("/v1/clubs/{}/front", c.f.club)).await.body;
    assert_eq!(front["visits_not_sent"], json!([]), "the visit is there");

    // They came in with that yes. The next time it is asked again.
    assert_eq!(enter(Value::Null).await.status, 201);
    assert_eq!(enters(&c), 2);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_goes_away_leaves_no_place_taken(pool: PgPool) {
    let c = club(pool).await;
    let link = c.f.link().await;
    let began = Instant::now();
    assert!(matches!(who(&c.f.app, &link, "0042").await, Ended::Said(_)));
    let whole = began.elapsed();
    // Gone at every moment there is: before the place is taken, while it is, and just as it is given back.
    for n in 0..90 {
        let _ = tokio::time::timeout(whole * n / 60, who(&c.f.app, &link, "0042")).await;
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let taken: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.connected_call WHERE until > now()").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(taken, 0);
}

/// Made up names that the system is slow to answer for.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn members_who_come_over_never_take_the_place_of_a_door(pool: PgPool) {
    let c = at_the_door(pool, far::CODE).await;
    let (_, door) = gate(&c, "Front", None).await;
    c.f.app.read(Uuid::now_v7(), harbor::reader::outside::Question::Ready).await.unwrap();
    let (link, address) = (c.f.link().await, format!("https://{}", far::members_host(far::CODE)));
    c.far.next.lock().unwrap().extend([Trouble::Silent; 14]);
    let mut coming = tokio::task::JoinSet::new();
    for n in 0..14 {
        let (app, link, address) = (c.f.app.clone(), link.clone(), address.clone());
        coming.spawn(async move {
            let began = Instant::now();
            (wire::whose(&app, &link, &address, &format!("X{n}"), "made-up", Duration::from_secs(3)).await, began.elapsed())
        });
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    c.far.next.lock().unwrap().clear();
    let places: Vec<i32> =
        sqlx::query_scalar("SELECT place FROM platform.connected_call WHERE until > now() ORDER BY place").fetch_all(&c.f.pool).await.unwrap();
    let began = Instant::now();
    assert_eq!(at_gate(&door).await.0, json!(true));
    assert!(began.elapsed() < Duration::from_secs(1), "{:?}", began.elapsed());
    let missed: i32 = sqlx::query_scalar("SELECT missed FROM platform.connected").fetch_one(&c.f.pool).await.unwrap();
    assert_eq!((missed, c.far.calls("/entry")), (0, 1), "the door had its answer from the other system, with {places:?} taken");
    assert_eq!(places, [13, 14, 15]);
    let mut full = 0;
    while let Some(ended) = coming.join_next().await {
        let (Ended::NotReached(why), took) = ended.unwrap() else { panic!("somebody is known") };
        if why.starts_with("Too many requests") {
            full += 1;
            assert!(took < Duration::from_millis(1800), "a phone is not kept waiting for a place: {took:?}");
        }
    }
    assert_eq!(full, 11);
}
