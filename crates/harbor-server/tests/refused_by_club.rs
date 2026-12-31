//! A refused row holds up the clubs it is about and no other. When that cannot be told, it holds up all.
#![allow(clippy::unwrap_used)]

mod common;

use common::{A_NEW_KEY, Browser, Client, actor, app, day};
use harbor::app::App;
use harbor::imports::run_folder;
use harbor_core::check::Folder;
use harbor_core::format::{MANIFEST, manifest};
use serde_json::{Value, json};
use sqlx::PgPool;

struct World {
    app: App,
    boss: Client,
    north: String,
    south: String,
}

/// North has Ada, who pays, and South has Di. Each club has a move of its own.
async fn world(pool: &PgPool) -> World {
    let app = app(pool.clone());
    let browser = Browser::staff(&app, "rosa@example.com", &[("administrator", None)]).await;
    let boss = Client::new(&app)
        .with("cookie", &format!("harbor={}", browser.token()))
        .with("x-harbor-request", "1")
        .with("user-agent", "Mozilla/5.0 (Macintosh; Intel Mac OS X) Safari/605")
        .with("idempotency-key", A_NEW_KEY);
    let start = async |name: &str| {
        let body = json!({ "name": name, "source": "old", "size": "small", "switch_on": day() + chrono::Days::new(20), "billing_day": 1, "lead": "Rosa" });
        let made = boss.send("POST", "/v1/moves", Some(body)).await;
        assert_eq!(made.status, 201, "{}", made.body);
        made.body["id"].as_str().unwrap().to_string()
    };
    let (north, south) = (start("Tidewater North").await, start("Tidewater South").await);
    World { app, boss, north, south }
}

/// The files, with lines added to some of them.
fn files(more: &[(&str, &str)]) -> Folder {
    let mut f = Folder::from([(MANIFEST.to_string(), manifest("old").into_bytes())]);
    for (name, text) in [
        ("clubs", "id,name,time_zone,currency,country\nN,Tidewater North,America/New_York,USD,US\nS,Tidewater South,America/New_York,USD,US\n"),
        ("people", "id,first_name,last_name,birth_date,home_club_id\nada,Ada,Moss,1980-02-03,N\ndi,Di,Reed,1990-04-05,S\n"),
        ("contacts", "id,person_id,kind,value\nk1,ada,phone,+12025550101\n"),
        ("households", "id,name,primary_person_id\n"),
        ("household_members", "id,household_id,person_id,role\n"),
        ("plans", "id,name,billing_cadence\nsolo,Solo,monthly\n"),
        (
            "memberships",
            "id,plan_id,club_id,payer_person_id,state,starts_on,amount,currency,billed_through\nm1,solo,N,ada,active,2020-01-01,80.00,USD,2030-01-31\nm2,solo,S,di,active,2020-01-01,80.00,USD,2030-01-31\n",
        ),
        ("companies", "id,name\nco,Tidewater Foods\n"),
        ("membership_payers", "id,membership_id,person_id,company_id,pays,amount,currency,percent\n"),
        ("payment_methods", "id,payer_person_id,payer_company_id,club_id,provider,token_ref,kind\n"),
        ("membership_people", "id,membership_id,person_id\nmp1,m1,ada\nmp2,m2,di\n"),
        ("freezes", "id,membership_id,starts_on,ends_on\n"),
        ("invoices", "id,payer_person_id,club_id,membership_id,issued_on,amount,open,currency\n"),
        ("balances", "id,person_id,club_id,amount,currency,as_of\nb1,ada,N,20.00,USD,2030-01-31\n"),
    ] {
        let added: String = more.iter().filter(|m| m.0 == name).map(|m| format!("{}\n", m.1)).collect();
        f.insert(format!("{name}.csv"), format!("{text}{added}").into_bytes());
    }
    f
}

impl World {
    async fn load(&self, more: &[(&str, &str)]) {
        let done = run_folder(&self.app, &files(more), "export", false, &actor()).await.unwrap();
        assert_eq!(done.state, "done", "{:?}", done.failure);
    }

    async fn groups(&self, club: &str) -> Vec<Value> {
        let r = self.boss.get(&format!("/v1/moves/{club}/refused")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.body.as_array().unwrap().clone()
    }

    /// Whether the refused rows let this club go on.
    async fn free(&self, club: &str) -> bool {
        let all = self.boss.get(&format!("/v1/moves/{club}")).await.body;
        all["steps"].as_array().unwrap().iter().find(|s| s["key"] == "check").unwrap()["state"] == "done"
    }

    /// Gives one of the groups a reason, as the page does.
    async fn say(&self, club: &str, n: usize) {
        let g = self.groups(club).await[n].clone();
        let body = json!({ "about": "refused", "key": g["key"], "rows": g["rows"], "reason": "Test accounts." });
        let r = self.boss.send("POST", &format!("/v1/moves/{club}/reasons"), Some(body)).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }

    /// Memberships that are answered one by one under Switch, and hold up the club there.
    async fn one_by_one(&self, club: &str) -> Vec<String> {
        let all = self.boss.get(&format!("/v1/moves/{club}/who-pays")).await.body;
        let open = all["memberships"].as_array().unwrap().iter().filter(|m| m["reason"].is_null());
        let mut numbers: Vec<String> = open.map(|m| m["old_id"].as_str().unwrap().to_string()).collect();
        numbers.sort();
        numbers
    }

    async fn held(&self) -> (bool, bool) {
        (!self.free(&self.north).await, !self.free(&self.south).await)
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refused_row_holds_up_its_own_club_only(pool: PgPool) {
    let w = world(&pool).await;
    w.load(&[]).await;
    assert_eq!(w.held().await, (false, false));
    for (what, more) in [
        ("a person", ("people", "eve,Eve,Lane,1985-02-31,N")),
        ("a membership", ("memberships", "m3,solo,N,ada,active,2020-02-31,80.00,USD,2030-01-31")),
        ("a balance", ("balances", "b2,ada,N,ten,USD,2030-01-31")),
        ("a phone number", ("contacts", "k2,ada,phone,none")),
        ("a freeze", ("freezes", "f1,m1,2030-02-31,2030-03-01")),
        ("a membership with no last billed day", ("memberships", "m3,solo,N,ada,active,2020-01-01,80.00,USD,")),
        ("a way to pay of a company", ("payment_methods", "w1,,co,N,demo,,card")),
    ] {
        w.load(&[more]).await;
        assert_eq!(w.held().await, (true, false), "{what}");
        let by_itself = ["memberships", "balances"].contains(&more.0);
        assert_eq!((w.groups(&w.north).await.len(), w.groups(&w.south).await.len()), (usize::from(!by_itself), 0), "{what}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_row_whose_club_cannot_be_told_holds_up_every_club(pool: PgPool) {
    let w = world(&pool).await;
    for (what, more) in [
        ("a person of no club", ("people", "eve,Eve,Lane,1985-02-31,")),
        ("a club that is not in the files", ("memberships", "m3,solo,X,ada,active,2020-01-01,80.00,USD,2030-01-31")),
        ("a membership without a club", ("memberships", "m3,solo,,ada,active,2020-01-01,80.00,USD,2030-01-31")),
        ("a phone number of nobody", ("contacts", "k2,zoe,phone,+12025550109")),
        ("a freeze of no membership", ("freezes", "f1,m9,2030-02-01,2030-03-01")),
        ("a plan", ("plans", "duo,Duo,sometimes")),
        ("a line that is cut off", ("balances", "b2,ada,N")),
        ("a phone number of somebody else", ("contacts", "k3,zed,phone,+12025550108")),
    ] {
        w.load(&[more]).await;
        assert_eq!(w.held().await, (true, true), "{what}");
        if ["memberships", "balances"].contains(&more.0) {
            continue;
        }
        let (n, s) = (w.groups(&w.north).await, w.groups(&w.south).await);
        assert_eq!((&n[0]["everywhere"], &s[0]["everywhere"]), (&json!(1), &json!(1)), "{what}: {n:?}");
    }
    // Somebody who looked at it at one club did so for all.
    w.say(&w.north, 0).await;
    assert_eq!(w.held().await, (false, false));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_shared_bill_and_a_payer_of_two_clubs_hold_up_both(pool: PgPool) {
    let w = world(&pool).await;
    let second = ("memberships", "m3,solo,S,ada,active,2020-01-01,50.00,USD,2030-01-31");
    for (what, more) in [
        ("a membership of a payer of two", vec![second, ("memberships", "m4,solo,N,ada,active,2020-02-31,80.00,USD,2030-01-31")]),
        ("a balance of a payer of two", vec![second, ("balances", "b2,ada,N,ten,USD,2030-01-31")]),
        ("a person who pays at two", vec![second, ("contacts", "k2,ada,phone,none")]),
        ("a family of two clubs", vec![("households", "h1,Moss,ada"), ("household_members", "hm1,h1,di,sister")]),
        ("a bill for a membership at the other club", vec![("invoices", "i1,di,N,m2,2030-01-01,ten,0.00,USD")]),
    ] {
        w.load(&more).await;
        assert_eq!(w.held().await, (true, true), "{what}");
        if more.iter().any(|m| m.1.contains("ten,USD,2030") || m.1.contains("2020-02-31")) {
            continue;
        }
        assert_eq!(w.groups(&w.north).await[0]["everywhere"], 0, "{what}");
        // What was accepted for one club is not accepted for the other one.
        w.say(&w.north, 0).await;
        assert_eq!(w.held().await, (false, true), "{what}");
        sqlx::query("UPDATE platform.move_reason SET ended_at = now() WHERE ended_at IS NULL").execute(&pool).await.unwrap();
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_membership_that_moved_holds_up_the_old_club_and_the_new_one(pool: PgPool) {
    let w = world(&pool).await;
    w.load(&[("memberships", "m3,solo,S,di,active,2020-01-01,80.00,USD,2030-01-31")]).await;
    w.load(&[("memberships", "m3,solo,N,di,active,2020-02-31,80.00,USD,2030-01-31")]).await;
    // The new club has a row to correct. At the old one Harbor would go on billing it.
    assert_eq!(w.held().await, (true, false));
    assert_eq!((w.one_by_one(&w.north).await.len(), w.one_by_one(&w.south).await), (0, vec!["m3".to_string()]));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn rows_with_one_mistake_are_one_group_and_a_reason_covers_only_what_was_shown(pool: PgPool) {
    let w = world(&pool).await;
    let of = |club: &str, n: u32| ("payment_methods", format!("x{n},p{n},,{club},demo,tok_{n},card"));
    let load = async |rows: Vec<(&'static str, String)>| w.load(&rows.iter().map(|r| (r.0, r.1.as_str())).collect::<Vec<_>>()).await;
    load(vec![of("N", 1), of("N", 2), of("N", 3), of("S", 4)]).await;
    let n = w.groups(&w.north).await;
    assert_eq!((n.len(), &n[0]["rows"], &n[0]["values"]), (1, &json!(3), &json!(["p1", "p2", "p3"])), "{n:?}");
    assert_eq!(n[0]["message"], "payer_person_id points at something that is not in people.csv or was refused there.");
    let old = n[0].clone();
    w.say(&w.north, 0).await;
    assert_eq!(w.held().await, (false, true));

    // The next delivery has one that nobody looked at.
    load(vec![of("N", 1), of("N", 2), of("N", 3), of("N", 5), of("S", 4)]).await;
    let n = w.groups(&w.north).await;
    let rows = |given: bool| n.iter().find(|g| g["reason"].is_string() == given).unwrap()["rows"].clone();
    assert_eq!((n.len(), rows(true), rows(false)), (2, json!(3), json!(1)), "{n:?}");
    assert_eq!(w.held().await, (true, true));
    // An answer to a list that is not the one on the screen any more is not taken.
    let stale = json!({ "about": "refused", "key": old["key"], "rows": 3, "reason": "Test accounts." });
    assert_eq!(w.boss.send("POST", &format!("/v1/moves/{}/reasons", w.north), Some(stale)).await.status, 409);
    let open = n.iter().position(|g| g["reason"].is_null()).unwrap();
    w.say(&w.north, open).await;
    assert_eq!(w.held().await, (false, true));

    // Other words for the first three, with one of them missing from the files for a day.
    load(vec![of("N", 1), of("N", 2)]).await;
    w.say(&w.north, 0).await;
    load(vec![of("N", 1), of("N", 2), of("N", 3)]).await;
    assert_eq!(w.held().await, (false, false));
}

/// A reason from before clubs were told apart was given for one sentence, value and all, at every club.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn an_older_reason_still_counts_for_its_sentence_and_for_no_other(pool: PgPool) {
    use sha2::{Digest, Sha256};
    let w = world(&pool).await;
    let (n1, s1) = (("payment_methods", "x1,p1,,N,demo,tok_1,card"), ("payment_methods", "x2,p1,,S,demo,tok_2,card"));
    let sentence = "payer_person_id\npayer_person_id points at \"p1\", which is not in people.csv or was refused there.";
    let key = hex::encode(&Sha256::digest(sentence)[..12]);
    sqlx::query("INSERT INTO platform.move_reason (id, move_id, about, key, reason, actor) VALUES (gen_random_uuid(), $1::uuid, 'refused', $2, 'Test account.', '{\"name\": \"Rosa\"}')")
        .bind(&w.north)
        .bind(&key)
        .execute(&pool)
        .await
        .unwrap();
    w.load(&[n1, s1]).await;
    assert_eq!(w.held().await, (false, false));
    assert_eq!(w.groups(&w.south).await[0]["reason"], "Test account.");
    // Other words for it count as far as the first ones did.
    w.say(&w.north, 0).await;
    assert_eq!(w.held().await, (false, false));
    w.load(&[n1, s1, ("payment_methods", "x3,p7,,S,demo,tok_3,card")]).await;
    assert_eq!(w.held().await, (false, true));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn what_harbor_does_not_know_about_a_load_holds_up_every_club(pool: PgPool) {
    let w = world(&pool).await;
    w.load(&[("people", "eve,Eve,Lane,1985-02-31,N")]).await;
    assert_eq!(w.held().await, (true, false));
    // Loaded before clubs were noted.
    sqlx::query("UPDATE platform.import_problem SET club_keys = NULL").execute(&pool).await.unwrap();
    assert_eq!(w.held().await, (true, true));
    w.load(&[]).await;
    assert_eq!(w.held().await, (false, false));
    // More were refused than are listed.
    sqlx::query("UPDATE platform.import_batch SET more_refused = true").execute(&pool).await.unwrap();
    assert_eq!(w.held().await, (true, true));
}

/// A part of a bill is about the club of the membership and about the clubs of whoever pays it.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refused_part_of_a_bill_holds_up_the_club_of_its_membership(pool: PgPool) {
    let w = world(&pool).await;
    let part = |of: &'static str| ("membership_payers", of);
    for (what, part, held) in [
        ("Ada at her club", part("s1,m1,ada,,half,40.00,USD,"), (true, false)),
        ("Di for a membership at the other club", part("s1,m1,di,,half,40.00,USD,"), (true, true)),
        ("a company", part("s1,m1,,co,half,40.00,USD,"), (true, false)),
        ("for no membership", part("s1,m9,ada,,half,40.00,USD,"), (true, true)),
    ] {
        w.load(&[part]).await;
        assert_eq!(w.held().await, held, "{what}");
    }
}

/// Where Harbor charges already, what the files change of a membership waits for somebody.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_change_that_waits_for_an_answer_holds_up_its_own_club_only(pool: PgPool) {
    let w = world(&pool).await;
    let billed = day() - chrono::Days::new(1);
    let load = async |own: [u32; 3], prices: &[(&str, &str)]| {
        let mut f = files(&[]);
        let mut memberships = "id,plan_id,club_id,payer_person_id,state,starts_on,billed_through,amount,currency\n".to_string();
        for ((id, club, payer), price) in [("m1", "N", "ada"), ("m2", "S", "di"), ("m3", "N", "ada")].into_iter().zip(own) {
            let from = if id == "m3" { "2021-01-01" } else { "2020-01-01" };
            memberships += &format!("{id},solo,{club},{payer},active,{from},{billed},{price}.00,USD\n");
        }
        f.insert("memberships.csv".into(), memberships.into_bytes());
        let later: String = prices.iter().map(|(id, membership)| format!("{id},{membership},2040-01-01,95.00,USD\n")).collect();
        f.insert("price_changes.csv".into(), format!("id,membership_id,starts_on,amount,currency\n{later}").into_bytes());
        let done = run_folder(&w.app, &f, "export", false, &actor()).await.unwrap();
        assert_eq!(done.state, "done", "{:?}", done.failure);
    };
    let both = [("r1", "m1"), ("r2", "m2")];
    load([80, 80, 60], &both).await;
    assert_eq!(w.held().await, (false, false));
    sqlx::query("UPDATE platform.run_by SET runner = 'here', charge_from = now() WHERE area = 'payments'").execute(&pool).await.unwrap();

    // Two dearer ones are answered one by one, and are in no group beside that.
    load([90, 80, 65], &both).await;
    assert_eq!((w.one_by_one(&w.north).await, w.one_by_one(&w.south).await), (vec!["m1".to_string(), "m3".to_string()], vec![]));
    assert_eq!((w.groups(&w.north).await.len(), w.groups(&w.south).await.len()), (0, 0));

    // A price that the files no longer have is on no line of them, and still about one club.
    load([80, 80, 60], &both[1..]).await;
    let n = w.groups(&w.north).await;
    assert_eq!((n.len(), &n[0]["file"], &n[0]["everywhere"], &n[0]["values"]), (1, &json!("price_changes"), &json!(0), &json!(["r1"])), "{n:?}");
    assert_eq!(w.held().await, (true, false));
}
