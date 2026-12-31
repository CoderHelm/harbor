//! Classes at a club that works in Harbor while another system still gives the places.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{DateTime, Duration, SubsecRound, Utc};
use common::front::{Front, followed_with, nobody_knows_yet};
use common::{Client, Reply, actor, folder, program, with_person};
use harbor::app::Job;
use harbor::connected::command::due;
use harbor::imports::run_folder;
use harbor::moves::feeds;
use harbor_core::acting::faults::Fault;
use harbor_core::acting::pretend::{Membership, Person, Session, System};
use harbor_core::check::Folder;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

struct Class {
    f: Front,
    staff: Client,
    starts: DateTime<Utc>,
    id: Uuid,
    ben: Uuid,
}

fn files(starts: DateTime<Utc>, bookings: &str, all: bool) -> [(&'static str, String); 3] {
    [
        ("class_types", "id,name,minutes,capacity\nT1,Row,45,1\n".into()),
        ("class_sessions", format!("id,class_type_id,club_id,starts_at,capacity,all_bookings\nS1,T1,C1,{},1,{all}\n", starts.to_rfc3339())),
        ("class_bookings", format!("id,session_id,person_id,state,booked_at\n{bookings}")),
    ]
}

/// One class with one place there and one in line, for Ada and Ben who may both book.
async fn class(pool: PgPool) -> Class {
    let starts = (Utc::now() + Duration::days(2)).trunc_subsecs(0);
    let files = files(starts, "", false);
    let files: Vec<(&str, &str)> = files.iter().map(|(n, t)| (*n, t.as_str())).collect();
    let f = followed_with(pool, &files).await;
    let saved = f.save(0, &["classes"]).await;
    assert_eq!(saved.status, 200, "{}", saved.body);
    let mut system = System::default();
    for p in ["P1", "P2"] {
        system.people.insert(p.into(), Person::default());
        let one = Membership {
            person: p.into(),
            plan: "monthly".into(),
            starts_on: common::day(),
            ends_on: None,
            frozen: None,
            mark: None,
            made_at: Default::default(),
        };
        system.memberships.insert(format!("M{p}"), one);
    }
    system.sessions.insert("S1".into(), Session { places: 1, line: 1, starts_at: starts, opens_at: None });
    f.faults(system, &[]).await;
    let id = async |file: &str, key: &str| -> Uuid {
        sqlx::query_scalar("SELECT target_id FROM platform.import_record WHERE file = $1 AND source_key = $2")
            .bind(file)
            .bind(key)
            .fetch_one(&f.pool)
            .await
            .unwrap()
    };
    let (session, ben) = (id("class_sessions", "S1").await, id("people", "P2").await);
    let staff = with_person(&f.app, &["bookings.write", "schedule.read", "people.read", "desk.use"]).await;
    Class { f, staff, starts, id: session, ben }
}

impl Class {
    async fn book(&self, person: Uuid) -> Reply {
        self.staff.send("POST", "/v1/bookings", Some(json!({ "session_id": self.id, "person_id": person, "or_wait": true }))).await
    }
    async fn cancel(&self, booking: &Value) -> Reply {
        self.staff.send("POST", &format!("/v1/bookings/{}/cancel", booking["id"].as_str().unwrap()), Some(json!({}))).await
    }
    async fn load(&self, bookings: &str) {
        self.update(bookings, false).await;
    }
    /// An update that read the class to its end and says that these are all of its bookings.
    async fn load_all(&self, bookings: &str) {
        self.update(bookings, true).await;
    }
    /// Only what changed since the export before, as Harbor reads it most of the time.
    async fn update(&self, bookings: &str, all: bool) {
        let (files, app) = (self.files(bookings, all), program(&self.f.app).await);
        feeds::put(&app, "old", &files, false, None).await.unwrap();
        app.run(Job::Follow, None).await.unwrap();
        let batch: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch ORDER BY created_at DESC LIMIT 1").fetch_one(&self.f.pool).await.unwrap();
        for job in [Job::Check(batch), Job::Load(batch)] {
            app.run(job, None).await.unwrap();
        }
        let done: (String, bool, Vec<String>, Option<String>) =
            sqlx::query_as("SELECT state, whole, held_why, failure FROM platform.import_batch WHERE id = $1")
                .bind(batch)
                .fetch_one(&self.f.pool)
                .await
                .unwrap();
        assert_eq!(done, ("done".into(), false, vec![], None));
    }
    /// Everything the other system has.
    async fn load_whole(&self, bookings: &str) {
        let done = run_folder(&self.f.app, &self.files(bookings, true), "export", false, &actor()).await.unwrap();
        assert_eq!(done.state, "done", "{:?}", done.failure);
    }
    fn files(&self, bookings: &str, all: bool) -> Folder {
        let files = files(self.starts, bookings, all);
        folder(&files.iter().map(|(n, t)| (*n, t.as_str())).collect::<Vec<_>>())
    }
    /// The times of a request do not change, so the test goes around the rule.
    async fn decided(&self, at: &'static str) {
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE platform.command DISABLE TRIGGER command_goes_forward; UPDATE platform.command SET decided_at = {at};
             ALTER TABLE platform.command ENABLE TRIGGER command_goes_forward;"
        )))
        .execute(&self.f.pool)
        .await
        .unwrap();
    }
    /// Who has what here, as `Ada booked`.
    async fn here(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT p.first_name || ' ' || b.state FROM bookings.booking b JOIN people.person p ON p.id = b.person_id WHERE b.session_id = $1 ORDER BY 1",
        )
        .bind(self.id)
        .fetch_all(&self.f.pool)
        .await
        .unwrap()
    }
    async fn there(&self) -> Vec<String> {
        let mut all: Vec<String> = self.f.system().await.other.bookings.values().map(|b| format!("{} {}", b.person, b.state)).collect();
        all.sort();
        all
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_other_system_gives_the_last_place(pool: PgPool) {
    let c = class(pool).await;
    let check = c.staff.get(&format!("/v1/bookings/check?session_id={}&person_id={}", c.id, c.f.ada)).await;
    assert_eq!(check.body["refusals"], json!([]), "Harbor's rules do not count there: {}", check.body);
    let ada = c.book(c.f.ada).await;
    assert_eq!((ada.status.as_u16(), &ada.body["state"]), (201, &json!("booked")), "{}", ada.body);
    let ben = c.book(c.ben).await;
    assert_eq!((ben.status.as_u16(), &ben.body["state"]), (201, &json!("waiting")), "{}", ben.body);
    // Harbor may not know everybody who waits there. Only the other system says at which place Ben stands, and for a day.
    for (told, hours, shown) in [("'3'", 1, json!(3)), ("'3'", 25, json!(null)), ("'0'", 1, json!(null)), ("'null'", 1, json!(null))] {
        let sql = format!(
            "ALTER TABLE platform.command DISABLE TRIGGER USER; UPDATE platform.command SET made = jsonb_set(made, '{{in_line}}', {told}), decided_at = now() - interval '{hours} hours' WHERE state = 'done'; ALTER TABLE platform.command ENABLE TRIGGER USER"
        );
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&c.f.pool).await.unwrap();
        let his = c.staff.get(&format!("/v1/people/{}/bookings", c.ben)).await.body["upcoming"][0].clone();
        let class = c.staff.get(&format!("/v1/schedule/sessions/{}", c.id)).await.body;
        assert_eq!((&his["waitlist_position"], &class["waitlist"][0]["waitlist_position"], &class["line_there"]), (&shown, &shown, &json!(true)), "{told}");
        assert_eq!(
            (his["waitlist_told_at"].is_null(), class["waitlist"][0]["waitlist_told_at"].is_null()),
            (shown.is_null(), shown.is_null()),
            "a number comes with its time"
        );
    }
    let twice = c.book(c.f.ada).await;
    assert_eq!(twice.status, 409, "{}", twice.body);
    assert_eq!((c.here().await, c.there().await), (vec!["Ada booked".into(), "Ben waiting".into()], vec!["P1 booked".into(), "P2 waiting".into()]));

    let went = c.cancel(&ada.body).await;
    assert_eq!((went.status.as_u16(), &went.body["state"]), (200, &json!("cancelled")), "{}", went.body);
    assert_eq!(c.there().await, ["P1 cancelled", "P2 booked"], "the next in line has the place there");
    assert_eq!(c.here().await, ["Ada cancelled", "Ben waiting"], "and here after the next update");
    c.load("booking-1,S1,P1,cancelled,2026-01-01T10:00:00Z\nbooking-2,S1,P2,booked,2026-01-01T10:01:00Z\n").await;
    assert_eq!(c.here().await, ["Ada cancelled", "Ben booked"], "the same two bookings, and no second copy of either");
}

const ADA: &str = "booking-1,S1,P1,booked,2026-01-01T10:00:00Z\n";
const BEN_WAITS: &str = "booking-2,S1,P2,waiting,2026-01-01T10:01:00Z\n";
const BEN: &str = "booking-2,S1,P2,booked,2026-01-01T10:01:00Z\n";

/// Some systems take a cancelled booking off every list, and an update then only shows that it is missing.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_cancelled_there_is_cancelled_here_and_the_next_in_line_has_the_place(pool: PgPool) {
    let c = class(pool).await;
    c.load_all(&format!("{ADA}{BEN_WAITS}")).await;
    assert_eq!(c.here().await, ["Ada booked", "Ben waiting"]);
    c.load_all(BEN).await;
    assert_eq!(c.here().await, ["Ada cancelled", "Ben booked"]);
    let places: (i32, i32, i32) =
        sqlx::query_as("SELECT capacity, taken, waiting FROM bookings.session WHERE id = $1").bind(c.id).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(places, (1, 1, 0), "no place more than there is");
    // It is there again, and nobody is left.
    c.load_all(ADA).await;
    assert_eq!(c.here().await, ["Ada booked", "Ben cancelled"]);
    c.load_all("").await;
    assert_eq!(c.here().await, ["Ada cancelled", "Ben cancelled"]);
}

/// The same when everything comes again at once.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_place_that_changed_hands_there_makes_no_second_one_in_a_whole_export(pool: PgPool) {
    let c = class(pool).await;
    c.load_whole(&format!("{ADA}{BEN_WAITS}")).await;
    c.load_whole(BEN).await;
    assert_eq!(c.here().await, ["Ada cancelled", "Ben booked"]);
    let places: (i32, i32, i32) =
        sqlx::query_as("SELECT capacity, taken, waiting FROM bookings.session WHERE id = $1").bind(c.id).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(places, (1, 1, 0));
}

/// Only an update that read the whole class says that a booking is not there any more.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_that_an_update_did_not_bring_or_could_not_read_stays(pool: PgPool) {
    let c = class(pool).await;
    c.load_all(&format!("{ADA}{BEN_WAITS}")).await;
    c.load(BEN_WAITS).await;
    assert_eq!(c.here().await, ["Ada booked", "Ben waiting"], "the update does not say that it has all of them");
    let refused = |state: &str| format!("booking-1,S1,P1,{state},2026-01-01T10:00:00Z\n{BEN_WAITS}");
    c.load_all(&refused("somehow")).await;
    assert_eq!(c.here().await, ["Ada booked", "Ben waiting"], "it is there, in words Harbor does not know");
    c.load_all(&format!(",S1,P1,booked,2026-01-01T10:00:00Z\n{BEN_WAITS}")).await;
    assert_eq!(c.here().await, ["Ada booked", "Ben waiting"], "a booking came without its number");
}

/// Whether a place opens the door is for the other system to say, wherever it decides who comes in.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_place_opens_no_door_where_the_other_system_decides_who_comes_in(pool: PgPool) {
    let c = class(pool).await;
    assert_eq!(c.book(c.f.ada).await.body["state"], "booked");
    let mut db = c.f.pool.acquire().await.unwrap();
    let club = harbor::access::Club::read(&mut db, c.f.club).await.unwrap();
    let mut seen = async |areas: &str| {
        let sql = format!("UPDATE platform.connected SET areas = '{areas}'");
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql)).execute(&mut *db).await.unwrap();
        let (from, to) = (c.starts - Duration::minutes(5), c.starts + Duration::minutes(5));
        // The list of a door is made of the same places, for everybody.
        let listed = harbor::access::places(&mut db, &club, None, from, to).await.unwrap().len();
        (harbor::access::may_enter(&mut db, c.f.ada, c.f.club, c.starts).await.unwrap().reason, listed)
    };
    assert_eq!(seen("{classes}").await, ("booked".into(), 1), "Harbor decides at this door");
    let (reason, listed) = seen("{classes,access}").await;
    assert_ne!(reason, "booked");
    assert_eq!(listed, 0);
}

/// Somebody books while an update is loaded, and then the load loses its lock. It stops, is taken up again, and the booking stays.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_made_while_an_update_loads_stays_though_the_load_begins_again(pool: PgPool) {
    let c = class(pool).await;
    let works = program(&c.f.app).await;
    feeds::put(&works, "old", &c.files("", true), false, None).await.unwrap();
    works.run(Job::Follow, None).await.unwrap();
    let batch: Uuid = sqlx::query_scalar("SELECT id FROM platform.import_batch ORDER BY created_at DESC LIMIT 1").fetch_one(&c.f.pool).await.unwrap();
    works.run(Job::Check(batch), None).await.unwrap();
    sqlx::raw_sql(
        "CREATE FUNCTION public.held() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_advisory_xact_lock(1, 1); RETURN NEW; END $$;
         CREATE TRIGGER held BEFORE UPDATE ON platform.import_batch FOR EACH ROW WHEN (NEW.rows_done > OLD.rows_done) EXECUTE FUNCTION public.held()",
    )
    .execute(&c.f.pool)
    .await
    .unwrap();
    let mut gate = c.f.pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(1, 1)").execute(&mut *gate).await.unwrap();
    let meanwhile = async {
        let waits = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
        let waiting = async |many: i64| {
            for _ in 0..500 {
                if sqlx::query_scalar::<_, i64>(waits).fetch_one(&c.f.pool).await.unwrap() == many {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            panic!("{many} do not wait");
        };
        // Its first rows are saved, and it stands still before the next ones.
        waiting(1).await;
        let mut next = c.f.pool.begin().await.unwrap();
        let queued = async { sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(harbor::db::lock_key("import writes")).execute(&mut *next).await.unwrap() };
        let first = async {
            waiting(2).await;
            gate.commit().await.unwrap();
        };
        tokio::join!(queued, first);
        waiting(1).await;
        let booked = tokio::time::timeout(std::time::Duration::from_secs(20), c.book(c.f.ada)).await.expect("a load holds nobody up");
        assert_eq!((booked.status.as_u16(), &booked.body["state"]), (201, &json!("booked")), "{}", booked.body);
        let holder = "SELECT pg_terminate_backend(pid) FROM pg_locks WHERE locktype = 'advisory' AND granted AND objsubid = 1 AND (classid::bigint << 32 | objid::bigint) = $1
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())";
        let ended: bool = sqlx::query_scalar(holder).bind(harbor::db::lock_key("import old")).fetch_one(&c.f.pool).await.unwrap();
        assert!(ended);
        next.commit().await.unwrap();
    };
    let (done, ()) = tokio::join!(harbor::imports::load(&works, batch, None), meanwhile);
    assert!(!done.unwrap(), "without its lock it stops");
    assert!(harbor::imports::load(&works, batch, None).await.unwrap());
    let state: String = sqlx::query_scalar("SELECT state FROM platform.import_batch WHERE id = $1").bind(batch).fetch_one(&c.f.pool).await.unwrap();
    assert_eq!(state, "done");
    assert_eq!((c.here().await, c.there().await), (vec!["Ada booked".to_string()], vec!["P1 booked".to_string()]));
}

/// A booking made there through Harbor while an update was being read is newer than the update.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_older_update_cancels_no_new_booking(pool: PgPool) {
    let c = class(pool).await;
    assert_eq!(c.book(c.f.ada).await.status, 201);
    c.decided("now() + interval '1 hour'").await;
    c.load_all("").await;
    assert_eq!(c.here().await, ["Ada booked"]);
    c.decided("now() - interval '1 hour'").await;
    c.load_all("").await;
    assert_eq!(c.here().await, ["Ada cancelled"]);
}

/// The other system does not say when booking opens. What it refused as too early counts for the class until the next full hour.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_class_that_is_not_open_yet_is_not_asked_about_at_each_look(pool: PgPool) {
    let c = class(pool).await;
    let opens = async |at: Option<DateTime<Utc>>| {
        let mut system = c.f.system().await.other;
        system.sessions.get_mut("S1").unwrap().opens_at = at;
        c.f.faults(system, &[]).await;
    };
    let look = async || c.staff.get(&format!("/v1/bookings/check?session_id={}&person_id={}", c.id, c.ben)).await.body["refusals"].clone();
    let asked = async || -> i64 { sqlx::query_scalar("SELECT count(*) FROM platform.command").fetch_one(&c.f.pool).await.unwrap() };
    opens(Some(Utc::now() + Duration::days(1))).await;
    assert_eq!(look().await, json!([]), "nobody has asked yet");
    let no = c.book(c.f.ada).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("booking_not_open")), "{}", no.body);
    // The clock may pass a full hour while this runs, so the refusal is put at now.
    c.decided("now()").await;
    let said = look().await;
    assert_eq!((&said[0]["code"], &said[0]["staff_may"]), (&json!("booking_not_open"), &json!(false)), "{said}");
    assert!(said[0]["text"].as_str().unwrap().starts_with("Booking for this class is not open yet."), "{said}");
    let no = c.book(c.ben).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("booking_not_open")), "{}", no.body);
    assert_eq!(asked().await, 1, "the second one was not asked there");

    opens(None).await;
    c.decided("now() - interval '1 hour'").await;
    assert_eq!(look().await, json!([]), "the hour is over");
    assert_eq!(c.book(c.ben).await.status, 201);
    assert_eq!(look().await, json!([]));
}

/// The club has typed in when booking opens there, so nobody has to try it first.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_booking_rules_say_when_booking_opens_there(pool: PgPool) {
    let c = class(pool).await;
    let look = async || c.staff.get(&format!("/v1/bookings/check?session_id={}&person_id={}", c.id, c.ben)).await.body["refusals"].clone();
    let asked = async || -> i64 { sqlx::query_scalar("SELECT count(*) FROM platform.command").fetch_one(&c.f.pool).await.unwrap() };
    let before = |days: i32, hours: i32| {
        let sql = format!("UPDATE bookings.booking_rule SET opens_days = {days}, opens_hours = {hours}");
        let pool = c.f.pool.clone();
        async move { sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await.unwrap() }
    };
    // The class is two days ahead.
    before(1, 1).await;
    assert_eq!(look().await, json!([]), "the rules of Harbor count there only once the club says so");
    sqlx::query("UPDATE platform.connected SET opens_by_rules = true").execute(&c.f.pool).await.unwrap();
    let said = look().await;
    let words: String = sqlx::query_scalar(
        "SELECT to_char((((s.starts_at AT TIME ZONE k.time_zone) - interval '1 day') AT TIME ZONE k.time_zone - interval '1 hour') AT TIME ZONE k.time_zone, '\"Booking opens on \"YYYY-MM-DD\" at \"HH24:MI\".\"') FROM bookings.session s JOIN platform.club k ON k.id = s.club_id WHERE s.id = $1",
    )
    .bind(c.id)
    .fetch_one(&c.f.pool)
    .await
    .unwrap();
    assert_eq!((&said[0]["code"], &said[0]["text"]), (&json!("booking_not_open"), &json!(words)), "{said}");
    let no = c.book(c.f.ada).await;
    assert_eq!((no.status.as_u16(), &no.body["type"], &no.body["detail"]), (409, &json!("booking_not_open"), &json!(words)), "{}", no.body);
    assert_eq!(asked().await, 0, "nothing was asked there");

    // Open by the rule, and refused there: the refusal counts.
    before(2, 1).await;
    assert_eq!(look().await, json!([]));
    let mut system = c.f.system().await.other;
    system.sessions.get_mut("S1").unwrap().opens_at = Some(Utc::now() + Duration::days(1));
    c.f.faults(system, &[]).await;
    let no = c.book(c.f.ada).await;
    assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("booking_not_open")), "{}", no.body);
    assert_eq!(asked().await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_full_class_is_full_by_the_same_name(pool: PgPool) {
    let c = class(pool).await;
    c.book(c.f.ada).await;
    let ask = json!({ "session_id": c.id, "person_id": c.ben });
    let full = c.staff.send("POST", "/v1/bookings", Some(ask)).await;
    assert_eq!((full.status.as_u16(), &full.body["type"]), (409, &json!("full")), "{}", full.body);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_whose_answer_is_lost_is_one_booking(pool: PgPool) {
    let c = class(pool).await;
    c.f.next(&[Fault::AnswerLost]).await;
    let key = Uuid::now_v7().to_string();
    let same =
        Client { app: c.f.app.clone(), headers: c.staff.headers.iter().filter(|h| h.0 != "idempotency-key").cloned().collect() }.with("idempotency-key", &key);
    let body = json!({ "session_id": c.id, "person_id": c.f.ada, "or_wait": true });
    let first = same.send("POST", "/v1/bookings", Some(body.clone())).await;
    assert_eq!((first.status.as_u16(), &first.body["state"]), (202, &json!("checking")), "{}", first.body);
    assert_eq!(first.body["detail"], "We are checking whether this went through. Please do not do it again yet.");
    // Somebody else presses as well, and somebody tries to cancel what nobody knows yet.
    let again = c.book(c.f.ada).await;
    assert_eq!((again.status.as_u16(), &again.body["id"]), (202, &first.body["id"]));
    c.f.pass(6).await;
    due(&program(&c.f.app).await).await.unwrap();
    let known = same.send("POST", "/v1/bookings", Some(body)).await;
    assert_eq!((known.status.as_u16(), &known.body["state"]), (201, &json!("booked")), "the same key hears how it ended: {}", known.body);
    assert_eq!((c.here().await, c.there().await), (vec!["Ada booked".to_string()], vec!["P1 booked".to_string()]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_older_update_never_undoes_a_booking(pool: PgPool) {
    let c = class(pool).await;
    c.book(c.f.ada).await;
    // The files were taken before the booking was made, and arrive after it.
    let later = |hours: &str| format!("UPDATE platform.command SET decided_at = decided_at + interval '{hours}'");
    sqlx::raw_sql(sqlx::AssertSqlSafe(later("1 hour"))).execute(&c.f.pool).await.unwrap();
    c.load("booking-9,S1,P2,waiting,2026-01-01T10:00:00Z\n").await;
    assert_eq!(c.here().await, ["Ada booked", "Ben waiting"]);
    c.load("booking-1,S1,P1,cancelled,2026-01-01T10:00:00Z\n").await;
    assert_eq!(c.here().await[0], "Ada booked");
    // A newer one counts.
    sqlx::raw_sql(sqlx::AssertSqlSafe(later("-1 hour"))).execute(&c.f.pool).await.unwrap();
    c.load("booking-1,S1,P1,cancelled,2026-01-01T10:00:00Z\n").await;
    assert_eq!(c.here().await[0], "Ada cancelled");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_in_the_middle_of_a_switch_is_made_once_in_harbor(pool: PgPool) {
    let c = class(pool).await;
    let hold = "UPDATE platform.connected SET holding_until = now() + interval '1 minute'";
    let take = async || {
        let mut tx = c.f.pool.begin().await.unwrap();
        sqlx::query("SELECT platform.changing_hands()").execute(&mut *tx).await.unwrap();
        sqlx::query("UPDATE platform.run_by SET runner = 'here' WHERE club_id = $1 AND area = 'classes'").bind(c.f.club).execute(&mut *tx).await.map(|_| ())?;
        tx.commit().await
    };
    // One is on its way when somebody switches, so nothing is switched.
    c.f.next(&[Fault::AnswerLost]).await;
    assert_eq!(c.book(c.f.ada).await.status, 202);
    assert!(take().await.is_err());
    c.f.pass(6).await;
    due(&program(&c.f.app).await).await.unwrap();
    assert_eq!(c.here().await, ["Ada booked"]);

    // One is asked for while the switch waits. By Harbor's own rules Ben has no membership here, and hears so.
    sqlx::query(hold).execute(&c.f.pool).await.unwrap();
    let ben = c.book(c.ben).await;
    assert_eq!((ben.status.as_u16(), &ben.body["held"]), (202, &json!(true)), "{}", ben.body);
    take().await.unwrap();
    c.f.pass(61).await;
    due(&program(&c.f.app).await).await.unwrap();
    let ended = c.staff.get(&format!("/v1/requests/{}", ben.body["id"].as_str().unwrap())).await.body;
    assert_eq!(ended["state"], "refused", "{ended}");
    assert_eq!(c.there().await, ["P1 booked"], "nothing was sent after the switch");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn who_came_is_written_there(pool: PgPool) {
    let c = class(pool).await;
    let ada = c.book(c.f.ada).await.body;
    let path = format!("/v1/schedule/sessions/{}/attendance", c.id);
    let mark = async |state: &str| c.staff.send("POST", &path, Some(json!({ "marks": [{ "booking_id": ada["id"], "state": state }] }))).await;
    let came = mark("attended").await;
    assert_eq!((came.status.as_u16(), &came.body[0]["state"]), (200, &json!("attended")), "{}", came.body);
    assert_eq!(c.there().await, ["P1 came"]);
    assert_eq!(mark("booked").await.body["type"], "not_possible_there");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_harbor_cannot_pass_on_is_said_and_not_left_out(pool: PgPool) {
    let c = class(pool).await;
    let ask = |more: Value| {
        let mut body = json!({ "session_id": c.id, "person_id": c.f.ada });
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    for more in [json!({ "reason": "A guest of ours" }), json!({ "spot_id": Uuid::now_v7() })] {
        let no = c.staff.send("POST", "/v1/bookings", Some(ask(more))).await;
        assert_eq!((no.status.as_u16(), &no.body["type"]), (409, &json!("not_possible_there")), "{}", no.body);
    }
    let ada = c.book(c.f.ada).await.body;
    let path = format!("/v1/bookings/{}/cancel", ada["id"].as_str().unwrap());
    let no = c.staff.send("POST", &path, Some(json!({ "waive": "Sick" }))).await;
    assert_eq!(no.body["type"], "not_possible_there", "{}", no.body);
    assert_eq!(c.there().await, ["P1 booked"]);
}

/// Harbor itself fails after it was sent. Nobody hears that nothing was done.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_booking_or_a_cancel_that_was_sent_is_never_told_as_nothing_done(pool: PgPool) {
    let c = class(pool).await;
    let ada = c.book(c.f.ada).await;
    assert_eq!(ada.status, 201, "{}", ada.body);
    c.f.fail_after_sending().await;
    nobody_knows_yet("a cancel", &c.cancel(&ada.body).await);
    nobody_knows_yet("a booking", &c.book(c.ben).await);
    assert_eq!(c.here().await, ["Ada booked"], "nothing is shown that nobody knows");
    let open: Vec<String> =
        sqlx::query_scalar("SELECT kind || ' ' || state FROM platform.command WHERE decided_at IS NULL ORDER BY 1").fetch_all(&c.f.pool).await.unwrap();
    assert_eq!(open, ["book sent", "cancel_booking sent"], "both are looked for");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_mark_in_the_roster_that_was_sent_is_never_told_as_nothing_done(pool: PgPool) {
    let c = class(pool).await;
    let ada = c.book(c.f.ada).await.body;
    c.f.fail_after_sending().await;
    let marks = json!({ "marks": [{ "booking_id": ada["id"], "state": "attended" }] });
    nobody_knows_yet("a mark", &c.staff.send("POST", &format!("/v1/schedule/sessions/{}/attendance", c.id), Some(marks)).await);
}
