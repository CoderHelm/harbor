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
            "id,plan_id,club_id,payer_person_id,state,starts_on,amount,currency\nm1,solo,N,ada,active,2020-01-01,80.00,USD\nm2,solo,S,di,active,2020-01-01,80.00,USD\n",
        ),
        ("membership_people", "id,membership_id,person_id\nmp1,m1,ada\nmp2,m2,di\n"),
        ("freezes", "id,membership_id,starts_on,ends_on\n"),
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
        ("a membership", ("memberships", "m3,solo,N,ada,active,2020-02-31,80.00,USD")),
        ("a balance", ("balances", "b2,ada,N,ten,USD,2030-01-31")),
        ("a phone number", ("contacts", "k2,ada,phone,none")),
        ("a freeze", ("freezes", "f1,m1,2030-02-31,2030-03-01")),
    ] {
        w.load(&[more]).await;
        assert_eq!(w.held().await, (true, false), "{what}");
        assert_eq!((w.groups(&w.north).await.len(), w.groups(&w.south).await.len()), (1, 0), "{what}");
    }
}
