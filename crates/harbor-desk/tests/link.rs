//! A door with its link cut in the middle, against a real Harbor on a real database.
#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use harbor::app::{App, Work, router};
use harbor::files::Files;
use harbor::signin::Install;
use harbor_core::access::SignedList;
use harbor_desk::desk::Desk;
use harbor_desk::drivers::Simulated;
use harbor_desk::link;
use harbor_desk::store::{Identity, Store};
use sqlx::PgPool;
use uuid::Uuid;

const UP: u8 = 0;
/// Nothing gets through.
const CUT: u8 = 1;
/// The question arrives and the answer is lost on the way back.
const HALF: u8 = 2;
/// The answer comes, and takes two seconds.
const LATE: u8 = 3;

/// Stands between the door and Harbor, and can be cut.
struct Wire {
    state: Arc<AtomicU8>,
    address: String,
}

impl Wire {
    fn to(harbor: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(AtomicU8::new(UP));
        let now = state.clone();
        std::thread::spawn(move || {
            for near in listener.incoming() {
                let (near, now, harbor) = (near.unwrap(), now.clone(), harbor.clone());
                std::thread::spawn(move || carry(near, &harbor, &now));
            }
        });
        Self { state, address }
    }
    fn set(&self, state: u8) {
        self.state.store(state, Ordering::SeqCst);
    }
}

fn carry(near: TcpStream, harbor: &str, now: &Arc<AtomicU8>) {
    if now.load(Ordering::SeqCst) == CUT {
        return;
    }
    let far = TcpStream::connect(harbor).unwrap();
    let (mut from_near, mut to_far) = (near.try_clone().unwrap(), far.try_clone().unwrap());
    let there = now.clone();
    std::thread::spawn(move || pass(&mut from_near, &mut to_far, || there.load(Ordering::SeqCst) != CUT));
    let (mut from_far, mut to_near) = (far, near);
    pass(&mut from_far, &mut to_near, || {
        if now.load(Ordering::SeqCst) == LATE {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        [UP, LATE].contains(&now.load(Ordering::SeqCst))
    });
}

fn pass(from: &mut TcpStream, to: &mut TcpStream, open: impl Fn() -> bool) {
    let mut some = [0u8; 16 * 1024];
    while let Ok(n) = from.read(&mut some) {
        if n == 0 || !open() || to.write_all(&some[..n]).is_err() {
            break;
        }
    }
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

struct Place {
    pool: PgPool,
    wire: Wire,
    club: Uuid,
    machine: Uuid,
    code: String,
}

async fn person(pool: &PgPool, club: Uuid, plan: Uuid, first: &str, card: &str, state: &str) -> Uuid {
    let (id, account, membership) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let run = async |sql: &'static str, ids: &[Uuid], words: &[&str]| {
        let mut q = sqlx::query(sql);
        for i in ids {
            q = q.bind(*i);
        }
        for w in words {
            q = q.bind(w.to_string());
        }
        q.execute(pool).await.unwrap();
    };
    run("INSERT INTO people.person (id, first_name, last_name) VALUES ($1, $2, 'Moss')", &[id], &[first]).await;
    run("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')", &[account, id, club], &[]).await;
    run(
        "INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ($1, $2, $3, $4, $5, '2020-01-01')",
        &[membership, account, plan, club],
        &[state],
    )
    .await;
    run(
        "INSERT INTO memberships.membership_person (id, membership_id, person_id, starts_on) VALUES ($1, $2, $3, '2020-01-01')",
        &[Uuid::now_v7(), membership, id],
        &[],
    )
    .await;
    run("INSERT INTO access.entry_credential (id, person_id, kind, value) VALUES ($1, $2, 'card', $3)", &[Uuid::now_v7(), id], &[card]).await;
    id
}

async fn place(pool: PgPool) -> Place {
    let files = Files::Folder(tempfile::tempdir().unwrap().keep());
    let app = App { sign_in: Arc::new(Install { links: true, ..Install::default() }), ..App::new(pool.clone(), files, Work::Caller) };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let harbor = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router(app)).await.unwrap() });
    let (club, plan, point) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US')")
        .bind(club)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'One Club', 'monthly')").bind(plan).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO access.point (id, club_id, name, kind) VALUES ($1, $2, 'Side door', 'door')").bind(point).bind(club).execute(&pool).await.unwrap();
    person(&pool, club, plan, "Ada", "TW1", "active").await;
    person(&pool, club, plan, "Ben", "TW2", "frozen").await;
    // The machine is added over the API by somebody who signed in, as staff do.
    let (token, _) = harbor::auth::sign_in_link(&pool, "administrator@example.com", "Administrator").await.unwrap();
    let wire = Wire::to(harbor);
    let at = wire.address.clone();
    let made: serde_json::Value = tokio::task::spawn_blocking(move || {
        let signed_in = ureq::post(format!("{at}/v1/session")).header("x-harbor-request", "1").send_json(serde_json::json!({ "token": token })).unwrap();
        let cookie = signed_in.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        ureq::post(format!("{at}/v1/access/machines"))
            .header("cookie", cookie)
            .header("x-harbor-request", "1")
            .send_json(serde_json::json!({ "point_id": point, "name": "Side door", "kind": "door" }))
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap()
    })
    .await
    .unwrap();
    Place { pool, wire, club, machine: made["machine_id"].as_str().unwrap().parse().unwrap(), code: made["code"].as_str().unwrap().into() }
}

fn start(folder: &Path) -> Arc<Desk> {
    Desk::open(folder, Store::identity(folder).unwrap().unwrap(), Some(Box::new(Simulated::default()))).unwrap()
}

/// Runs what waits for the network away from the server's own threads.
async fn away<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.unwrap()
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_door_works_while_the_link_is_down_and_every_entry_arrives_once(pool: PgPool) {
    let p = place(pool).await;
    let folder = tempfile::tempdir().unwrap().keep();
    let (server, code, at) = (p.wire.address.clone(), p.code.clone(), folder.clone());
    let paired = away(move || {
        // Typed in small letters without the lines, it is the same code. It works once.
        let paired = link::pair(&server, &code.replace('-', " ").to_lowercase()).unwrap();
        assert!(link::pair(&server, &code).is_err());
        Store::save_identity(&at, &Identity { server, paired: paired.clone() }).unwrap();
        paired
    })
    .await;
    assert_eq!((paired.machine_id, paired.club_id), (p.machine, p.club));

    let desk = start(&folder);
    let d = desk.clone();
    away(move || {
        assert!(d.scan("TW1").unwrap().decision.allowed);
        assert_eq!(d.scan("TW2").unwrap().decision.reason, "frozen");
        assert_eq!(d.scan("nobody").unwrap().decision.reason, "unknown");
        d.fetch_list().unwrap();
        d.report().unwrap();
    })
    .await;

    // The link is cut in the middle: sent, taken by Harbor, and the answer never comes.
    p.wire.set(HALF);
    let d = desk.clone();
    away(move || {
        assert!(d.send().is_err());
        assert_eq!(d.waiting(), 3, "it cannot know that they arrived");
    })
    .await;
    p.wire.set(CUT);
    let d = desk.clone();
    away(move || {
        let ada = d.scan("tw1").unwrap();
        assert!(ada.offline && ada.decision.allowed);
        assert_eq!(d.scan("TW2").unwrap().decision.reason, "frozen");
        assert_eq!(d.scan("nobody").unwrap().decision.reason, "not_on_list");
        assert!(d.send().is_err());
    })
    .await;
    drop(desk);

    // The power goes as well. What was written down is still there, and so is the list.
    let at = folder.clone();
    let desk = away(move || {
        let d = start(&at);
        assert_eq!(d.waiting(), 6);
        assert!(d.scan("TW1").unwrap().decision.allowed);
        d
    })
    .await;
    p.wire.set(UP);
    let (a, b) = (desk.clone(), desk.clone());
    // Two senders at once, and once more for luck.
    tokio::join!(away(move || a.send().unwrap()), away(move || b.send().unwrap()));
    let d = desk.clone();
    away(move || {
        d.send().unwrap();
        assert_eq!(d.waiting(), 0);
    })
    .await;
    let rows: Vec<(i64, bool, bool, String)> =
        sqlx::query_as("SELECT sequence, let_in, offline, reason FROM access.entry ORDER BY sequence").fetch_all(&p.pool).await.unwrap();
    let rows: Vec<(i64, bool, bool, &str)> = rows.iter().map(|r| (r.0, r.1, r.2, r.3.as_str())).collect();
    assert_eq!(
        rows,
        [
            (1, true, false, "ok"),
            (2, false, false, "frozen"),
            (3, false, false, "unknown"),
            (4, true, true, "ok"),
            (5, false, true, "frozen"),
            (6, false, true, "not_on_list"),
            (7, true, true, "ok"),
        ]
    );
    let (os, devices): (String, serde_json::Value) = sqlx::query_as("SELECT platform, devices FROM access.machine").fetch_one(&p.pool).await.unwrap();
    assert!(os.starts_with(std::env::consts::OS) && devices[0]["name"] == "Simulated door");

    // A lost machine is switched off: its key ends, and it forgets who it may let in.
    sqlx::query("UPDATE access.machine SET switched_off_at = now(), switched_off_why = 'Stolen', key_hash = NULL").execute(&p.pool).await.unwrap();
    let d = desk.clone();
    away(move || assert!(d.scan("TW1").is_err())).await;
    p.wire.set(CUT);
    let d = desk.clone();
    away(move || assert!(!d.scan("TW1").unwrap().decision.allowed)).await;
    assert!(Store::open(&folder, &Store::identity(&folder).unwrap().unwrap()).unwrap().list().unwrap().is_none());
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_changed_list_opens_no_door(pool: PgPool) {
    let p = place(pool).await;
    let long = "TW-MEMBER-0000-4417";
    sqlx::query(
        "INSERT INTO access.entry_credential (id, person_id, kind, value) SELECT gen_random_uuid(), id, 'card', $1 FROM people.person WHERE first_name = 'Ada'",
    )
    .bind(long)
    .execute(&p.pool)
    .await
    .unwrap();
    let folder = tempfile::tempdir().unwrap().keep();
    let (server, code, at) = (p.wire.address.clone(), p.code.clone(), folder.clone());
    away(move || {
        let paired = link::pair(&server, &code).unwrap();
        Store::save_identity(&at, &Identity { server, paired }).unwrap();
        start(&at).fetch_list().unwrap();
    })
    .await;
    p.wire.set(CUT);
    let file = folder.join("allow-list.json");
    let text = std::fs::read_to_string(&file).unwrap();
    // The salt is random letters, and three of them can spell a short word. So it is looked at apart.
    let mut list: serde_json::Value = serde_json::from_str(serde_json::from_str::<SignedList>(&text).unwrap().list.as_str()).unwrap();
    assert!(list["salt"].take().is_string());
    let cards: usize = list["people"].as_array().unwrap().iter().map(|one| one["cards"].as_array().unwrap().len()).sum();
    assert!(cards > 1, "{list}");
    let said = list.to_string();
    assert!(!["Ada", "Moss", "TW1", "TW-"].iter().any(|word| said.contains(word)), "no names and no card numbers: {said}");
    assert!(!text.contains("Ada Moss") && !text.contains(long), "nor anywhere else in the file");
    std::fs::write(&file, text.replace("2020-01-01", "2019-01-01")).unwrap();
    let at = folder.clone();
    away(move || assert_eq!(start(&at).scan("TW1").unwrap().decision.reason, "not_on_list")).await;
}

/// Where Harbor asks another system first, its answer may take longer, and the list says how long. The list lets Ada in, so a door
/// that gives up too soon would open while Harbor's no is on the way.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_door_waits_for_harbor_while_harbor_waits_for_another_system(pool: PgPool) {
    let p = place(pool).await;
    let folder = tempfile::tempdir().unwrap().keep();
    let (server, code, at) = (p.wire.address.clone(), p.code.clone(), folder.clone());
    away(move || Store::save_identity(&at, &Identity { paired: link::pair(&server, &code).unwrap(), server }).unwrap()).await;
    let desk = start(&folder);
    let scan = async |state: u8| {
        p.wire.set(UP);
        let d = desk.clone();
        away(move || d.fetch_list().unwrap()).await;
        p.wire.set(state);
        let d = desk.clone();
        away(move || d.scan("TW1").unwrap()).await
    };
    assert!(scan(LATE).await.offline, "Harbor decides alone and is quick, so two seconds are no link");

    sqlx::raw_sql(
        "INSERT INTO platform.feed (id, source) VALUES (gen_random_uuid(), 'old');
         INSERT INTO platform.app_connection (id, feed_id, connector) SELECT gen_random_uuid(), id, 'harbour-cloud' FROM platform.feed;
         INSERT INTO platform.connected (club_id, connection_id, areas, without_answer) SELECT c.id, a.id, '{access}', 'copy' FROM platform.club c, platform.app_connection a;
         INSERT INTO platform.run_by (id, club_id, area, runner) SELECT gen_random_uuid(), id, 'access', 'there' FROM platform.club ON CONFLICT DO NOTHING",
    )
    .execute(&p.pool)
    .await
    .unwrap();
    let late = scan(LATE).await;
    assert!(!late.offline, "the door waited: {late:?}");
    let begun = std::time::Instant::now();
    assert!(scan(CUT).await.offline);
    assert!(begun.elapsed() < std::time::Duration::from_secs(3), "a link that is down does not take that long");
}
