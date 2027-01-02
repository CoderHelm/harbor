//! Codes that a member's phone makes by itself, at a desk and at a door that lost its link.
#![allow(clippy::unwrap_used)]

mod common;

use chrono::{DateTime, Duration, SubsecRound, Utc};
use common::Client;
use common::desk::{Place, member, person, place};
use harbor::connected::pass::{self, Holder};
use harbor_core::access::{AllowList, SignedList, decide_offline, open_list};
use harbor_core::phone_code::{Seen, message, write, write_harbors};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

/// A signed in phone.
struct Phone {
    key: EcdsaKeyPair,
    by: Holder,
}

impl Phone {
    async fn of(p: &Place, person: Uuid) -> Self {
        let random = SystemRandom::new();
        let made = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, made.as_ref(), &random).unwrap();
        let session = sign_in(p, person, Some(key.public_key().as_ref())).await;
        Self { key, by: Holder { person, session } }
    }
    fn code(&self, pass: Uuid, at: DateTime<Utc>) -> String {
        let at = u32::try_from(at.timestamp()).unwrap();
        let signed = self.key.sign(&SystemRandom::new(), &message(pass, at)).unwrap();
        write(pass, at, signed.as_ref().try_into().unwrap())
    }
    async fn keep(&self, p: &Place, people: &[Uuid], moves: bool) -> Result<Vec<(Uuid, Uuid)>, String> {
        let mut tx = p.app.pool.begin().await.unwrap();
        let made = pass::keep(&mut tx, &common::actor(), self.by, people, moves).await.map_err(|e| format!("{e:?}"))?;
        tx.commit().await.unwrap();
        Ok(made)
    }
    async fn pass(&self, p: &Place, person: Uuid) -> Uuid {
        let all = self.keep(p, &[self.by.person, person], false).await.unwrap();
        all.iter().find(|(who, _)| *who == person).unwrap().1
    }
    async fn sign_out(&self, p: &Place) {
        sqlx::query("UPDATE members.session SET ended_at = now(), ended_why = 'signed_out' WHERE id = $1")
            .bind(self.by.session)
            .execute(&p.app.pool)
            .await
            .unwrap();
    }
}

async fn sign_in(p: &Place, person: Uuid, key: Option<&[u8]>) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "WITH app AS (INSERT INTO members.app (id, name, key, origins, redirects, scopes, made_by) VALUES (gen_random_uuid(), 'Phone', 'hbp_' || $1::uuid::text, '{}', '{}', '{profile}', '{}') RETURNING id)
         INSERT INTO members.session (id, app_id, person_id, email, scopes, code_hash, code_expires_at, code_used_at, redirect, challenge, expires_at, idle_until, key_print, key_point)
         SELECT $1, app.id, $2, 'ada@example.com', '{profile}', $1::uuid::text, now(), now(), 'https://example.com', 'x', now() + interval '90 days', now() + interval '30 days',
           CASE WHEN $3::bytea IS NOT NULL THEN 'print' END, $3 FROM app",
    )
    .bind(id)
    .bind(person)
    .bind(key)
    .execute(&p.app.pool)
    .await
    .unwrap();
    id
}

async fn family(pool: PgPool) -> Place {
    let p = place(pool).await;
    member(&p.app.pool, p.ada, &[p.ada, p.leo], p.club, p.plan, "active").await;
    sqlx::query("UPDATE people.relationship SET rights = rights || '{book_for}'").execute(&p.app.pool).await.unwrap();
    p
}

/// A machine at a door of its own, as opposed to the desk.
async fn door(p: &Place, name: &str) -> Client {
    let point = p.made("/v1/access/points", json!({ "club_id": p.club, "name": name, "kind": "door" })).await;
    let made = p.made("/v1/access/machines", json!({ "point_id": point["id"], "club_id": p.club, "name": name, "kind": "door" })).await;
    let paired = Client::new(&p.app).with("x-harbor-pair", made["code"].as_str().unwrap()).send("POST", "/v1/machine/pair", None).await;
    assert_eq!(paired.status, 200, "{}", paired.body);
    Client::new(&p.app).with("x-harbor-machine", paired.body["key"].as_str().unwrap())
}

async fn check(door: &Client, text: &str) -> String {
    let said = door.send("POST", "/v1/machine/check", Some(json!({ "text": text }))).await;
    assert_eq!(said.status, 200, "{}", said.body);
    said.body["decision"]["reason"].as_str().unwrap().into()
}

/// What the door keeps for when it has no link.
async fn list(p: &Place, door: &Client) -> AllowList {
    let signed: SignedList = serde_json::from_value(door.get("/v1/machine/allow-list").await.body).unwrap();
    let key: Vec<u8> = p.one("SELECT public_key FROM access.signing_key WHERE retired_at IS NULL").await;
    open_list(&key, p.club, &signed).unwrap()
}

fn alone(list: &AllowList, text: &str, at: DateTime<Utc>) -> String {
    decide_offline(list, &[], &mut Seen::default(), text, at).1.reason
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_from_a_phone_opens_one_door_once(pool: PgPool) {
    let p = family(pool).await;
    let (phone, side) = (Phone::of(&p, p.ada).await, door(&p, "Side door").await);
    let pass = phone.pass(&p, p.ada).await;
    assert_eq!(phone.pass(&p, p.ada).await, pass, "asked again, it is the same pass");
    let code = phone.code(pass, Utc::now());
    assert_eq!(p.scan(&code).await["entry"]["let_in"], true);
    assert_eq!(check(&side, &code).await, "code_used", "a picture of it, at another door");
    assert_eq!(check(&side, &phone.code(pass, Utc::now() + Duration::seconds(5))).await, "ok");
    assert_eq!(check(&side, &phone.code(pass, Utc::now() - Duration::seconds(60))).await, "code_old");
    let other = Phone::of(&p, p.leo).await;
    assert_eq!(check(&side, &other.code(pass, Utc::now())).await, "unknown", "signed by another phone");
    assert_eq!(p.one::<i64>("SELECT count(*) FROM platform.audit_log WHERE action = 'pass.given' AND subject_id IS NOT NULL").await, 1);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_pass_is_on_one_phone_and_moves_a_few_times_a_day(pool: PgPool) {
    let p = family(pool).await;
    let side = door(&p, "Side door").await;
    let mut last = Phone::of(&p, p.ada).await;
    let mut pass = last.pass(&p, p.ada).await;
    for n in 0..4 {
        let next = Phone::of(&p, p.ada).await;
        assert!(next.keep(&p, &[p.ada], false).await.unwrap_err().contains("pass_elsewhere"));
        let moved = next.keep(&p, &[p.ada], true).await;
        if n == 3 {
            assert!(moved.unwrap_err().contains("pass_moved_often"));
            assert_eq!(check(&side, &last.code(pass, Utc::now())).await, "ok", "the one before goes on");
            break;
        }
        assert_eq!(check(&side, &last.code(pass, Utc::now())).await, "pass_ended");
        (last, pass) = (next, moved.unwrap()[0].1);
    }
    // It is the same for a phone that signs nothing itself.
    let bare = Holder { person: p.ada, session: sign_in(&p, p.ada, None).await };
    let mut tx = p.app.pool.begin().await.unwrap();
    let no = format!("{:?}", pass::keep(&mut tx, &common::actor(), bare, &[p.ada], false).await.unwrap_err());
    assert!(no.contains("pass_elsewhere"), "{no}");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_code_from_harbor_opens_each_door_once_and_ends_with_the_sign_in(pool: PgPool) {
    let p = family(pool).await;
    let (side, back) = (door(&p, "Side door").await, door(&p, "Back door").await);
    let session = sign_in(&p, p.ada, None).await;
    let mut tx = p.app.pool.begin().await.unwrap();
    let pass = pass::keep(&mut tx, &common::actor(), Holder { person: p.ada, session }, &[p.ada], false).await.unwrap()[0].1;
    let harbor = harbor::access::signing(&mut tx).await.unwrap().pair;
    tx.commit().await.unwrap();
    let code = |ago: i64| write_harbors(&harbor, pass, Utc::now() - Duration::seconds(ago));

    // The lobby, and the turnstile behind it.
    let text = code(0);
    assert_eq!((check(&side, &text).await, check(&side, &text).await), ("ok".into(), "ok".into()), "held still");
    assert_eq!(check(&back, &text).await, "ok");
    sqlx::query("UPDATE access.used_code SET used_at = used_at - interval '6 seconds'").execute(&p.app.pool).await.unwrap();
    assert_eq!((check(&side, &text).await, check(&back, &text).await), ("code_used".into(), "code_used".into()));

    assert_eq!(check(&side, &code(38)).await, "ok");
    let old = side.send("POST", "/v1/machine/check", Some(json!({ "text": code(43) }))).await.body;
    assert_eq!(old["decision"]["words"], "This code is old. Open the app again.");
    let forger = Ed25519KeyPair::from_pkcs8(Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap().as_ref()).unwrap();
    assert_eq!(check(&side, &write_harbors(&forger, pass, Utc::now())).await, "unknown");
    // A phone that signs nothing has no key, and nobody can sign in its place.
    let thief = Phone::of(&p, p.leo).await;
    assert_eq!(check(&side, &thief.code(pass, Utc::now())).await, "unknown");

    // A door without its link takes it by its list, once.
    let kept = list(&p, &side).await;
    let key: Vec<u8> = p.one("SELECT public_key FROM access.signing_key WHERE retired_at IS NULL").await;
    let (mut seen, now, text) = (Seen::default(), Utc::now(), code(0));
    let mut says = |after| decide_offline(&kept, &key, &mut seen, &text, now + Duration::seconds(after)).1.reason;
    assert_eq!((says(1), says(10)), ("ok".into(), "code_used".into()));

    sqlx::query("UPDATE members.app SET clubs = ARRAY[$1::uuid]").bind(p.other_club).execute(&p.app.pool).await.unwrap();
    assert_eq!(check(&side, &code(1)).await, "pass_ended", "the app does not show this club");
    sqlx::query("UPDATE members.app SET clubs = NULL").execute(&p.app.pool).await.unwrap();
    assert_eq!(check(&side, &code(2)).await, "ok");
    sqlx::query("UPDATE members.session SET ended_at = now(), ended_why = 'signed_out' WHERE id = $1").bind(session).execute(&p.app.pool).await.unwrap();
    assert_eq!(check(&side, &code(3)).await, "pass_ended");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_desk_sees_that_somebody_just_came_in_at_another_door(pool: PgPool) {
    let p = family(pool).await;
    let point = p.made("/v1/access/points", json!({ "club_id": p.club, "name": "Side door", "kind": "door" })).await;
    let phone = Phone::of(&p, p.ada).await;
    let pass = phone.pass(&p, p.ada).await;
    let first = p.post("/v1/desk/scan", json!({ "club_id": p.club, "point_id": point["id"], "text": phone.code(pass, Utc::now()) })).await.body;
    assert_eq!((&first["entry"]["let_in"], &first["just_in"]), (&json!(true), &json!(null)), "{first}");
    let second = p.scan(&phone.code(pass, Utc::now() + Duration::seconds(5))).await;
    assert_eq!(second["just_in"]["point"], "Side door", "{second}");
    sqlx::raw_sql("ALTER TABLE access.entry DISABLE TRIGGER USER; UPDATE access.entry SET happened_at = happened_at - interval '2 minutes'")
        .execute(&p.app.pool)
        .await
        .unwrap();
    assert_eq!(p.scan(&phone.code(pass, Utc::now() + Duration::seconds(10))).await["just_in"], json!(null));
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn signing_out_ends_the_codes_also_at_a_door_without_its_link(pool: PgPool) {
    let p = family(pool).await;
    let (phone, side) = (Phone::of(&p, p.ada).await, door(&p, "Side door").await);
    let (own, childs) = (phone.pass(&p, p.ada).await, phone.pass(&p, p.leo).await);
    let kept = list(&p, &side).await;
    let now = Utc::now();
    assert_eq!((alone(&kept, &phone.code(own, now), now), alone(&kept, &phone.code(childs, now), now)), ("ok".into(), "ok".into()));

    phone.sign_out(&p).await;
    for pass in [own, childs] {
        assert_eq!(check(&side, &phone.code(pass, Utc::now())).await, "pass_ended");
    }
    // A door that cannot hear of it goes by the list it has, and by that for no longer than the list is good.
    let late = kept.good_until + Duration::seconds(1);
    assert!(kept.good_until <= now + Duration::hours(24) + Duration::minutes(1));
    assert_eq!(alone(&kept, &phone.code(own, late), late), "not_on_list");
    let shown = p.staff.get(&format!("/v1/access/machines?club_id={}", p.club)).await.body;
    assert_eq!(shown[0]["list_until"].as_str().unwrap().parse::<DateTime<Utc>>().unwrap().timestamp(), kept.good_until.timestamp());
    // The first list after that has no phone.
    let next = list(&p, &side).await;
    assert!(next.people.iter().any(|l| l.id == p.ada) && next.people.iter().all(|l| l.phones.is_empty()));
    assert_eq!(alone(&next, &phone.code(own, Utc::now()), Utc::now()), "not_on_list");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_childs_code_ends_on_the_18th_birthday_in_the_club(pool: PgPool) {
    let p = family(pool).await;
    let db = &p.app.pool;
    let (phone, side) = (Phone::of(&p, p.ada).await, door(&p, "Side door").await);
    phone.pass(&p, p.ada).await;
    let childs = phone.pass(&p, p.leo).await;
    assert_eq!(check(&side, &phone.code(childs, Utc::now())).await, "ok");
    // These two clubs never have the same day, so this works at any hour. In the first the birthday has begun.
    for (zone, n, says) in [("Pacific/Kiritimati", 1, "pass_ended"), ("Pacific/Pago_Pago", 2, "ok")] {
        sqlx::query(
            "WITH club AS (INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES (gen_random_uuid(), $2, $2, 'USD', 'US') RETURNING id)
             UPDATE people.person SET home_club_id = club.id, birth_date = ((now() AT TIME ZONE 'Pacific/Kiritimati')::date - interval '18 years')::date FROM club WHERE person.id = $1",
        )
        .bind(p.leo)
        .bind(zone)
        .execute(db)
        .await
        .unwrap();
        assert_eq!(check(&side, &phone.code(childs, Utc::now() + Duration::seconds(5 * n))).await, says, "{zone}");
    }
    // The door loses its link before the birthday. Its list may still be good on the day itself, and the child's code is not.
    let mut kept = list(&p, &side).await;
    let begins: DateTime<Utc> = p.one("SELECT ((now() AT TIME ZONE 'Pacific/Kiritimati')::date)::timestamp AT TIME ZONE 'Pacific/Pago_Pago'").await;
    let until = kept.people.iter().find(|l| l.id == p.leo).unwrap().phones[0].until;
    // The database keeps whole microseconds.
    assert_eq!(until, begins.min(kept.good_until).trunc_subsecs(6));
    kept.good_until = begins + Duration::hours(1);
    let (before, after) = (until - Duration::seconds(5), until + Duration::seconds(5));
    assert_eq!(alone(&kept, &phone.code(childs, before), before), "ok");
    assert_eq!(alone(&kept, &phone.code(childs, after), after), "pass_ended");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_right_taken_back_ends_the_code_of_that_child_and_no_other(pool: PgPool) {
    let p = family(pool).await;
    let db = &p.app.pool;
    let mia = person(db, p.club, "Mia", "2020-05-06").await;
    member(db, p.ada, &[mia], p.club, p.plan, "active").await;
    sqlx::query(
        "INSERT INTO people.relationship (id, from_person_id, to_person_id, kind, rights) VALUES (gen_random_uuid(), $1, $2, 'guardian', '{book_for}')",
    )
    .bind(p.ada)
    .bind(mia)
    .execute(db)
    .await
    .unwrap();
    let (phone, side) = (Phone::of(&p, p.ada).await, door(&p, "Side door").await);
    let all = phone.keep(&p, &[p.ada, p.leo, mia], false).await.unwrap();
    let pass = |who| all.iter().find(|a| a.0 == who).unwrap().1;
    let mut says = Vec::new();
    for rights in ["{book_for}", "{view}"] {
        sqlx::query("UPDATE people.relationship SET rights = $1::text[] WHERE to_person_id = $2").bind(rights).bind(p.leo).execute(db).await.unwrap();
        let at = Utc::now() + Duration::seconds(5 * says.len() as i64);
        for who in [p.ada, p.leo, mia] {
            says.push(check(&side, &phone.code(pass(who), at)).await);
        }
    }
    assert_eq!(says, ["ok", "ok", "ok", "ok", "pass_ended", "ok"]);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_code_of_an_app_opens_only_the_clubs_of_that_app(pool: PgPool) {
    let p = family(pool).await;
    let (phone, side) = (Phone::of(&p, p.ada).await, door(&p, "Side door").await);
    let pass = phone.pass(&p, p.ada).await;
    for (club, says, phones) in [(p.club, "ok", 1), (p.other_club, "pass_ended", 0)] {
        sqlx::query("UPDATE members.app SET clubs = ARRAY[$1::uuid]").bind(club).execute(&p.app.pool).await.unwrap();
        assert_eq!(check(&side, &phone.code(pass, Utc::now())).await, says);
        let kept = list(&p, &side).await;
        assert_eq!(kept.people.iter().find(|l| l.id == p.ada).unwrap().phones.len(), phones);
    }
}
