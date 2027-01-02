#![allow(clippy::unwrap_used)]

mod common;
mod routes;
mod town;

use std::collections::{BTreeSet, HashMap};

use common::{Browser, Client, actor, app, described, folder};
use harbor::app::App;
use harbor::{auth, imports};
use routes::Asks::{Any, Bills, BillsAndSets, Both, ItsOwnKey, May, Nothing, PersonOnly, Report, SignedIn, Together};
use routes::Where::Its;
use routes::{Asks, NOBODY};
use serde_json::{Value, json};
use sqlx::PgPool;
use town::{Town, at, id};
use uuid::Uuid;

/// Every route there is: its method, path and name.
fn spec() -> Vec<(String, String, String)> {
    described().into_iter().map(|r| (r.method, r.path, r.name)).collect()
}

/// What a line asks for, with or without the rest of it being for people only.
fn inside(asks: &Asks) -> &Asks {
    if let PersonOnly(inner) = asks { inner } else { asks }
}

/// Someone who can do exactly these things, at every club.
async fn someone(app: &App, name: &str, permissions: &[&str]) -> Browser {
    let list: Vec<String> = permissions.iter().map(|p| p.to_string()).collect();
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ($1, $2)").bind(name).bind(list).execute(&app.pool).await.unwrap();
    Browser::staff(app, &format!("{}@example.com", name.replace(' ', "-")), &[(name, None)]).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_route_checks_what_its_caller_may_do(pool: PgPool) {
    let app = app(pool);
    Browser::staff(&app, "ada@example.com", &[]).await;
    let (table, spec) = (routes::all(), spec());
    let known: BTreeSet<&str> = table.iter().map(|r| r.0).collect();
    let there: BTreeSet<&str> = spec.iter().map(|r| r.2.as_str()).collect();
    assert_eq!(known.len(), table.len(), "a route has two lines in tests/routes");
    let forgotten: Vec<_> = there.difference(&known).collect();
    assert!(forgotten.is_empty(), "say in tests/routes what these ask of their caller, as docs/routes.md describes: {forgotten:?}");
    let gone: Vec<_> = known.difference(&there).collect();
    assert!(gone.is_empty(), "these are in tests/routes and nowhere else: {gone:?}");
    let routes = described();
    let open: BTreeSet<&str> = routes.iter().filter(|r| r.open).map(|r| r.name.as_str()).collect();
    let for_anyone: BTreeSet<&str> = table.iter().filter(|r| r.1 == Nothing).map(|r| r.0).collect();
    assert_eq!(open, for_anyone, "a route that needs nobody signed in says security(()) beside its path and Nothing in tests/routes");

    let club = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.club (id, name, time_zone, currency, country) VALUES ($1, 'Tidewater North', 'America/New_York', 'USD', 'US')")
        .bind(club)
        .execute(&app.pool)
        .await
        .unwrap();
    // For each permission somebody with everything but it. For what a route needs together somebody with that and little
    // else, and somebody with that at one club.
    let needs = |a: &Asks| match inside(a) {
        May(p, _) => vec![*p],
        Both(p, q) | Together(p, q) => vec![*p, *q],
        Bills(_) => vec!["billing.write", "billing.read"],
        BillsAndSets(_) => vec!["billing.write", "billing.read", "settings.manage"],
        Report(p) => vec!["reports.read", *p],
        Any(list) => list.to_vec(),
        _ => vec![],
    };
    // Everything a route needs at once, or each thing that is enough by itself.
    let ways = |a: &Asks| match inside(a) {
        Both(..) | Together(..) | Bills(_) | BillsAndSets(_) | Report(_) => vec![needs(a)],
        _ => needs(a).into_iter().map(|p| vec![p]).collect(),
    };
    let needed: BTreeSet<&str> = table.iter().flat_map(|r| needs(&r.1)).collect();
    let (mut without, mut with, mut none_of) = (HashMap::new(), HashMap::new(), HashMap::new());
    for p in needed {
        // Whoever sees the billing of a club sees that of each member, so both have to be missing.
        let rest: Vec<&str> = auth::PERMISSIONS.iter().copied().filter(|x| *x != p && (p != "accounts.read" || *x != "billing.read")).collect();
        without.insert(p, someone(&app, &format!("no {p}"), &rest).await);
    }
    for way in table.iter().flat_map(|r| ways(&r.1)).collect::<BTreeSet<_>>() {
        let has: BTreeSet<&str> = way.iter().copied().chain(["staff.manage", "people.read", "memberships.read"]).collect();
        let role = format!("with {}", way.join(" "));
        let everywhere = someone(&app, &role, &has.into_iter().collect::<Vec<_>>()).await;
        let at_one = Browser::staff(&app, &format!("one-{}@example.com", way.join("-")), &[(&role, Some(vec![club]))]).await;
        with.insert(way, (everywhere, at_one));
    }
    for (_, asks, _) in &table {
        if let Any(list) = inside(asks)
            && !none_of.contains_key(list)
        {
            let without: Vec<&str> = auth::PERMISSIONS.iter().copied().filter(|x| !list.contains(x)).collect();
            let name = format!("none of {}", list.join(" "));
            none_of.insert(*list, someone(&app, &name, &without).await);
        }
    }
    let (guest, everyone) = (Browser::new(&app), someone(&app, "with everything", auth::PERMISSIONS).await);
    // A key that was given all there is.
    let key = common::with_key(&app, auth::PERMISSIONS).await;
    for (name, asks, body) in &table {
        let (asks, person_only) = (inside(asks), matches!(asks, PersonOnly(_)));
        let (method, path, _) = spec.iter().find(|r| r.2 == *name).unwrap();
        let path = &body.as_str().map_or(path.clone(), |q| format!("{path}?{q}"));
        let ask = async |b: &Browser| b.send(method, path, Some(1), (method != "GET").then(|| body.clone())).await;
        let r = ask(&guest).await;
        if *asks == Nothing {
            assert_ne!(r.body["type"], "signed_out", "{name}");
            continue;
        }
        if *asks == ItsOwnKey {
            let staff = ask(&everyone).await;
            assert_eq!((r.status.as_u16(), staff.status.as_u16()), (401, 401), "{name} without a key of its own");
            continue;
        }
        assert_eq!((r.status.as_u16(), &r.body["type"]), (401, &json!("signed_out")), "{name} without signing in");
        let nobody = Browser::new(&app);
        nobody.link("nobody@example.com").await;
        let r = ask(&nobody).await;
        if *asks == SignedIn {
            // An empty answer to a passkey is a wrong one, and that says nothing about what somebody may do.
            let wrong = r.status == 403 && r.body["type"] == "refused" && ["addPasskey", "proveWithPasskey"].contains(name);
            assert!(wrong || ![401, 403].contains(&r.status.as_u16()), "{name} for oneself: {} {}", r.status, r.body);
            continue;
        }
        assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("no_role")), "{name} without a role");
        let sent = Client { app: app.clone(), headers: key.headers.clone() }.with("idempotency-key", name).with("if-match", "\"1\"");
        let r = sent.send(method, path, (method != "GET").then(|| body.clone())).await;
        assert_eq!(
            r.status == 403,
            person_only,
            "{name} with a key that may do everything: {} {}. Write person(...) in tests/routes for what only a person can do",
            r.status,
            r.body
        );
        let lacking: Vec<&Browser> = match asks {
            Any(list) => vec![&none_of[list]],
            _ => needs(asks).into_iter().map(|p| &without[p]).collect(),
        };
        for b in lacking {
            let r = ask(b).await;
            assert_eq!((r.status.as_u16(), &r.body["type"]), (403, &json!("forbidden")), "{name} without what it needs: {}", r.body);
        }
        for way in ways(asks) {
            let (everywhere, at_one) = &with[&way];
            let r = ask(everywhere).await;
            assert!(![401, 403].contains(&r.status.as_u16()), "{name} with {way:?}: {} {}", r.status, r.body);
            // The same at one club only. What names a club names another one here.
            let r = ask(at_one).await;
            let refused = (r.status.as_u16(), &r.body["type"]) == (403, &json!("forbidden"));
            let passes = matches!(asks, May(_, Its) | Together(..) | Bills(Its) | Report(_) | Any(_));
            assert_eq!(refused, !passes, "{name} with {way:?} at one club: {} {}", r.status, r.body);
        }
    }
    // The routes for staff that are not in the description: files sent straight to a local server.
    for (upload, needs) in [(format!("/v1/imports/{NOBODY}/files/0"), "imports.run"), (format!("/v1/content/images/{NOBODY}/file"), "content.write")] {
        assert_eq!(guest.send("PUT", &upload, None, None).await.status, 401);
        assert_eq!(without[needs].send("PUT", &upload, None, None).await.status, 403);
    }
}

/// Opened without a sign in, by a password, a link or the secret in the request. So they read it first.
const OPEN: &[&str] = &[
    "signInWithLink",
    "beginSignIn",
    "finishSignIn",
    "signOut",
    "readMethodLink",
    "openMethodLink",
    "backFromMethodLink",
    // What was sent says who they are: a code or a token of a member, or a link in an email.
    "makeMemberTokens",
    "signMemberOut",
    "stopNews",
];

/// A key may do part of these, and which part stands in the request. A key may pause a run, and only a person starts one.
const READ_FOR_A_KEY: [&str; 1] = ["changeBillingRun"];

/// Freezing takes another permission than the other changes, a view the one of its list, and so does handing over the files of
/// one system. Which one it is stands in the request.
const READ_FOR_THE_KIND: [&str; 3] = ["changeMembership", "addView", "newImport"];

/// Whoever may not do something does not learn what it asks for.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_refusal_comes_before_the_request_is_read(pool: PgPool) {
    let app = app(pool);
    Browser::staff(&app, "ada@example.com", &[]).await;
    let (table, spec) = (routes::all(), spec());
    let line = |name: &str| table.iter().find(|r| r.0 == name).unwrap_or_else(|| panic!("{name} has no line in tests/routes"));
    let mut without = HashMap::new();
    for p in auth::PERMISSIONS {
        let others: Vec<&str> = auth::PERMISSIONS.iter().copied().filter(|x| x != p).collect();
        without.insert(*p, someone(&app, &format!("no {p}"), &others).await);
    }
    // It may read one list, which is as little as a key can have.
    let (guest, nobody, reader) = (Browser::new(&app), Browser::new(&app), someone(&app, "reader", &["audit.read"]).await);
    nobody.link("nobody@example.com").await;
    let (all, little) = (common::with_key(&app, auth::PERMISSIONS).await, common::with_key(&app, &["audit.read"]).await);
    let (mut open, mut wrong) = (BTreeSet::new(), Vec::new());
    for (method, path, name) in spec.iter().filter(|r| r.0 != "GET") {
        let asks = &line(name).1;
        let needs: &[&str] = match inside(asks) {
            Nothing => {
                open.insert(name.as_str());
                continue;
            }
            May(p, _) => &[*p],
            Both(p, q) | Together(p, q) => &[*p, *q],
            Bills(_) => &["billing.write", "billing.read"],
            BillsAndSets(_) => &["billing.write", "billing.read", "settings.manage"],
            Report(p) => &["reports.read", *p],
            Any(list) => list,
            ItsOwnKey => {
                for body in [None, Some(json!({}))] {
                    if guest.send(method, path, Some(1), body).await.status != 401 {
                        open.insert(name.as_str());
                    }
                }
                continue;
            }
            _ => &[],
        };
        for body in [None, Some(json!({}))] {
            let mut answers = vec![("no sign in", 401, guest.send(method, path, Some(1), body.clone()).await)];
            if *inside(asks) != SignedIn {
                answers.push(("no role", 403, nobody.send(method, path, Some(1), body.clone()).await));
            }
            let key = async |key: &Client| {
                let sent = Client { app: app.clone(), headers: key.headers.clone() }.with("idempotency-key", name).with("if-match", "\"1\"");
                sent.send(method, path, body.clone()).await
            };
            if matches!(asks, PersonOnly(_)) && !READ_FOR_A_KEY.contains(&name.as_str()) {
                answers.push(("a key", 403, key(&all).await));
            }
            if !needs.is_empty() && !needs.contains(&"audit.read") {
                answers.push(("a key with little", 403, key(&little).await));
                answers.push(("a role with little", 403, reader.send(method, path, Some(1), body.clone()).await));
            }
            if let May(p, _) = inside(asks)
                && !READ_FOR_THE_KIND.contains(&name.as_str())
            {
                answers.push(("a role without it", 403, without[p].send(method, path, Some(1), body.clone()).await));
            }
            for (who, status, r) in answers {
                if r.status != status {
                    wrong.push(format!("{name} by {who}: {} {}", r.status, r.body));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "take body: Sent<T> and read it after the permission, as docs/routes.md says:\n{}", wrong.join("\n"));
    assert_eq!(open, OPEN.iter().copied().collect(), "these read a request before they know who sent it");
}

/// What a key can still do with money, and why it may: a person decides after it, the payer acts on the provider's own page,
/// or it writes down what already happened. Everything else that takes money or changes what somebody owes is for a person.
const MONEY_FOR_A_KEY: &[&str] = &[
    // It works something out. A person starts it.
    "previewBillingRun",
    "compareBillingRun",
    "previewSplit",
    "readStoredFile",
    "changeProving",
    "addBillingProof",
    // An account, and a bill for one that Harbor does not charge by itself, as tests/key_money.rs shows.
    "openAccount",
    "changeCompanyBilling",
    "createInvoice",
    // The payer does the rest where the provider asks for a card. The last two only work in a demo.
    "storePaymentMethod",
    "makeMethodLinks",
    "makePayLink",
    "pretendToStore",
    "pretendToPay",
    // Paid elsewhere: cash, a check or a wire. With a way to pay on file it is refused, as tests/key_money.rs shows.
    "takePayment",
    "sellGiftCard",
    "takeOnOldPayment",
    "recordDeposit",
    "matchDeposit",
    "settlePayoutLine",
    // It takes nothing: a question, a promise that gives more time, or a payment that is stopped.
    "askAboutPayment",
    "cancelPayment",
    "promiseToPay",
    "askToWriteOff",
    // It stops the runs that start by themselves. Only a person lets them go on, as tests/by_itself.rs shows.
    "pauseBillingByItself",
];

#[test]
fn what_a_key_can_do_with_money_is_named() {
    let (table, spec) = (routes::all(), spec());
    let asks = |route: &routes::Route, permission: &str| match inside(&route.1) {
        May(p, _) => *p == permission,
        Both(p, q) | Together(p, q) => [*p, *q].contains(&permission),
        Bills(_) => permission == "billing.write",
        BillsAndSets(_) => ["billing.write", "settings.manage"].contains(&permission),
        Report(p) => ["reports.read", *p].contains(&permission),
        Any(list) => list.contains(&permission),
        _ => false,
    };
    let for_people = |route: &routes::Route| matches!(route.1, PersonOnly(_));
    let changes = |route: &routes::Route| spec.iter().any(|r| r.2 == route.0 && r.0 != "GET");
    let money = ["billing.write", "billing.refund", "memberships.sell", "memberships.write"];
    let open: BTreeSet<&str> = table.iter().filter(|r| changes(r) && !for_people(r) && money.iter().any(|p| asks(r, p))).map(|r| r.0).collect();
    assert_eq!(
        open,
        MONEY_FOR_A_KEY.iter().copied().collect(),
        "write person(...) in tests/routes and ask for caller.person() first, or say here why a key may"
    );
    // A permission that only opens what a person has to do is worth nothing to a key, so none can have it.
    // `memberships.except` is asked for beside another one, so no line names it. Where one of several is enough, it counts only
    // if none of the others can be given to a key.
    let by_another =
        |route: &routes::Route, p: &str| matches!(inside(&route.1), Any(list) if list.iter().any(|q| *q != p && !auth::NEVER_FOR_A_KEY.contains(q)));
    for p in auth::PERMISSIONS.iter().filter(|p| !["schedule.own", "schedule.away", "memberships.except"].contains(*p)) {
        let with: Vec<_> = table.iter().filter(|r| asks(r, p) && !by_another(r, p)).collect();
        let empty = !with.is_empty() && with.iter().all(|r| for_people(r));
        assert_eq!(empty, auth::NEVER_FOR_A_KEY.contains(p), "{p} in NEVER_FOR_A_KEY");
    }
}

/// What a key can change at the desk and at the doors. Who comes in, what is sold and paid, the drawer and prices are for a person.
const DESK_FOR_A_KEY: &[&str] = &[
    "addGuest",
    "cancelGuest",
    "finishDeskNote",
    "takeWaiting",
    "leaveWaiting",
    "lendItem",
    "takeLoanBack",
    "setPhoto",
    "addPoint",
    // The stock is counted, and what was delivered is written down.
    "moveStock",
];

#[test]
fn what_a_key_can_do_at_the_desk_is_named() {
    let (table, spec) = (routes::all(), spec());
    let changes = |name: &str| spec.iter().any(|r| r.2 == name && r.0 != "GET");
    let open: BTreeSet<&str> = table.iter().filter(|r| changes(r.0) && matches!(r.1, May("desk.use" | "access.manage", _))).map(|r| r.0).collect();
    assert_eq!(
        open,
        DESK_FOR_A_KEY.iter().copied().collect(),
        "write person(...) in tests/routes and ask for caller.person() first, or say here why a key may"
    );
}

/// Harmless for a program: it reads what the desk sees, or changes what a member can undo.
const HARMLESS: &[&str] = &[
    "people.read",
    "content.read",
    "content.write",
    "memberships.read",
    "schedule.read",
    "schedule.write",
    "bookings.write",
    "desk.use",
    "documents.read",
    "documents.write",
    "audit.read",
];

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_form_hears_from_the_server_what_is_sensitive(pool: PgPool) {
    for p in auth::PERMISSIONS {
        let lists = [auth::NEVER_FOR_A_KEY.contains(p), auth::SENSITIVE.contains(p), HARMLESS.contains(p)];
        assert_eq!(lists.iter().filter(|l| **l).count(), 1, "{p} is in one of NEVER_FOR_A_KEY, SENSITIVE and HARMLESS");
        // What is private or reaches far ends, and so does what changes something.
        let changes = ["content.write", "schedule.write", "bookings.write", "desk.use", "documents.write"].contains(p);
        if !auth::NEVER_FOR_A_KEY.contains(p) {
            assert_eq!(auth::needs_a_last_day(p), auth::SENSITIVE.contains(p) || changes, "whether a key with {p} needs a last day");
        }
        assert!(!(auth::SENSITIVE.contains(p) && auth::WITHOUT_A_LAST_DAY.contains(p)), "{p} is sensitive, so it is not for good");
    }
    for p in auth::SEEN_WITH.iter().flat_map(|(p, reads)| reads.iter().chain([p])) {
        assert!(auth::PERMISSIONS.contains(p), "there is no {p} any more");
    }
    for p in auth::NEVER_FOR_A_KEY.iter().chain(auth::SENSITIVE).chain(auth::WITHOUT_A_LAST_DAY).chain(HARMLESS) {
        assert!(auth::PERMISSIONS.contains(p), "there is no {p} any more");
    }
    let app = common::app(pool);
    let r = common::with_person(&app, auth::PERMISSIONS).await.get("/v1/keys/permissions").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let said: Vec<(&str, bool)> = r.body.as_array().unwrap().iter().map(|p| (p["name"].as_str().unwrap(), p["sensitive"].as_bool().unwrap())).collect();
    let all: Vec<(&str, bool)> = auth::PERMISSIONS.iter().filter(|p| !auth::NEVER_FOR_A_KEY.contains(p)).map(|p| (*p, !HARMLESS.contains(p))).collect();
    assert_eq!(said, all);
    for p in r.body.as_array().unwrap() {
        let name = p["name"].as_str().unwrap();
        assert_eq!((&p["needs_last_day"], &p["seen_with"]), (&json!(auth::needs_a_last_day(name)), &json!(auth::key_seen_with(name))), "{p}");
    }
}

const BUILT_IN: [&str; 9] =
    ["Club manager", "Front desk", "Member services", "Finance", "Schedule manager", "Coach", "Content editor", "Content approver", "Read only"];

/// Asks for every route as every role, and says where the answer is not the one in `routes::who`.
async fn not_as_written(app: &App, round: &str) -> Vec<String> {
    let (table, spec) = (routes::all(), spec());
    let mut wrong = Vec::new();
    for role in BUILT_IN {
        let who = Browser::staff(app, &format!("{round}-{}@example.com", role.to_lowercase().replace(' ', "-")), &[(role, None)]).await;
        for (roles, names) in routes::who::WHO {
            for name in *names {
                let (method, path, _) = spec.iter().find(|r| r.2 == *name).unwrap();
                let body = &table.iter().find(|r| r.0 == *name).unwrap().2;
                let path = body.as_str().map_or(path.clone(), |q| format!("{path}?{q}"));
                let r = who.send(method, &path, Some(1), (method != "GET").then(|| body.clone())).await;
                let refused = (r.status.as_u16(), &r.body["type"]) == (403, &json!("forbidden"));
                if refused == roles.contains(&role) || r.status == 401 {
                    wrong.push(format!("{role} {name}: {} {}", r.status, r.body));
                }
            }
        }
    }
    wrong
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn every_role_harbor_begins_with_may_do_its_work_and_no_more(pool: PgPool) {
    let app = app(pool);
    Browser::staff(&app, "ada@example.com", &[]).await;
    let spec = spec();
    let there: BTreeSet<&str> = spec.iter().map(|r| r.2.as_str()).collect();
    let placed: Vec<&str> = routes::who::WHO.iter().flat_map(|w| w.1).chain(routes::who::ANYONE).copied().collect();
    let known: BTreeSet<&str> = placed.iter().copied().collect();
    assert_eq!(known.len(), placed.len(), "a route has two places in tests/routes/who.rs");
    let forgotten: Vec<_> = there.symmetric_difference(&known).collect();
    assert!(forgotten.is_empty(), "say in tests/routes/who.rs which roles use these, and take out what is gone: {forgotten:?}");
    let built_in: BTreeSet<String> =
        sqlx::query_scalar("SELECT name FROM platform.role WHERE NOT everything").fetch_all(&app.pool).await.unwrap().into_iter().collect();
    assert_eq!(built_in, BUILT_IN.map(String::from).into());

    let wrong = not_as_written(&app, "first").await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The table notices when the front desk sees the money of the whole club.
    sqlx::query("UPDATE platform.role SET permissions = permissions || '{billing.read}' WHERE name = 'Front desk'").execute(&app.pool).await.unwrap();
    let wrong = not_as_written(&app, "second").await;
    assert!(wrong.iter().any(|w| w.starts_with("Front desk readBilling:")) && wrong.iter().all(|w| w.starts_with("Front desk ")), "{}", wrong.join("\n"));
}

/// What is served beside the description has no line in `routes`, so it is named here with why.
const BESIDE: &[&str] = &[
    // Only a demo serves these, and tests/hosted.rs asks for them. A visitor has no account yet.
    "/v1/demo",
    "/v1/demo/staff",
    "/v1/demo/old-system.zip",
    // The member's side of a demo. tests/demo_member.rs asks for each, in a demo and in an install that is none.
    "/v1/demo/me",
    "/v1/demo/me/balance",
    "/v1/demo/me/bookings",
    "/v1/demo/me/bookings/{id}",
    "/v1/demo/me/card",
    "/v1/demo/me/classes",
    "/v1/demo/me/classes/fits",
    "/v1/demo/me/classes/{id}/cover",
    "/v1/demo/me/clubs",
    "/v1/demo/me/clubs/{id}/today",
    "/v1/demo/me/documents",
    "/v1/demo/me/documents/signed",
    "/v1/demo/me/documents/{id}/file",
    "/v1/demo/me/entry-code",
    "/v1/demo/me/household",
    "/v1/demo/me/coach-photos/{id}",
    "/v1/demo/me/images/{id}/{width}",
    "/v1/demo/me/look",
    "/v1/demo/me/memberships",
    "/v1/demo/me/memberships/{id}/changes",
    "/v1/demo/me/memberships/{id}/changes/preview",
    "/v1/demo/me/memberships/{id}/options",
    "/v1/demo/me/messages",
    "/v1/demo/me/payments",
    "/v1/demo/me/receipts",
    "/v1/demo/me/receipts/{id}",
    "/v1/demo/me/receipts/{id}/file",
    "/v1/demo/me/requests",
    "/v1/demo/me/requests/{id}",
    "/v1/demo/me/sign-links",
    "/v1/demo/me/space-bookings",
    "/v1/demo/me/space-bookings/{id}",
    "/v1/demo/me/spaces",
    "/v1/demo/me/usual-classes",
    "/v1/demo/me/{*rest}",
    "/v1/demo/member",
    // The front door of a server with many teams, for people who are in no team yet. tests/teams.rs asks for each.
    "/v1/hosting/start",
    "/v1/hosting/codes",
    "/v1/hosting/links",
    "/v1/hosting/session",
    "/v1/hosting/addresses/{name}",
    "/v1/hosting/teams",
    "/v1/hosting/teams/{id}",
    "/v1/hosting/teams/{id}/enter",
    "/v1/hosting/teams/{id}/open",
    // The same as the described one, without a look at the database.
    "/v1/health",
    // The same as the described one, for the database all teams or all copies share.
    "/v1/ready",
    // Files for a local server. The test above asks for them as well.
    "/v1/content/images/{id}/file",
    "/v1/imports/{id}/files/{n}",
    // Payment providers call it. They have no key and sign what they send.
    "/v1/payments/notices/{id}",
    // The description itself, which is public.
    "/v1/openapi.json",
    // The pages where a member signs in, tried in developers.rs, member_sign_in.rs and member_ways.rs.
    "/v1/oauth/email",
    "/v1/oauth/code",
    "/v1/oauth/person",
    "/v1/oauth/password",
    "/v1/oauth/passkey",
    "/v1/oauth/passkey/ask",
    "/v1/oauth/go-on",
    "/v1/oauth/provider",
    "/v1/oauth/back",
    "/v1/oauth/my-sign-in",
    "/v1/oauth/my-sign-in/ask",
    "/v1/oauth/not-me",
    // The reference made from the description, and files for a club's own pages. All public.
    "/v1/reference",
    "/v1/pages/{file}",
    "/elements/{file}",
    // Everything that does not exist.
    "/v1/{*rest}",
    "NOBODYS",
];

#[test]
fn no_route_is_served_beside_the_description() {
    let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
    let mut found = BTreeSet::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let source = std::fs::read_to_string(&path).unwrap();
                for call in [".route(", ".route_service(", ".nest_service("] {
                    for after in source.split(call).skip(1) {
                        found.insert(after.trim_start().split(',').next().unwrap().trim_matches('"').to_string());
                    }
                }
            }
        }
    }
    assert_eq!(
        found,
        BESIDE.iter().copied().map(String::from).collect(),
        "add a route with routes!, so that it is described and checked. docs/routes.md says how"
    );
}

struct Clubs {
    app: App,
    north: Uuid,
    south: Uuid,
    ada: Uuid,
    ben: Uuid,
    cleo: Uuid,
}

/// Ada is at North, Ben at South, and Cleo is at South with a membership at each.
async fn clubs(pool: PgPool) -> Clubs {
    let app = app(pool);
    let files = folder(&[
        ("clubs", "id,name,time_zone,currency,country\nC1,Tidewater North,America/New_York,USD,US\nC2,Tidewater South,America/New_York,USD,US\n"),
        ("people", "id,first_name,last_name,birth_date\nP1,Ada,Moss,1980-02-03\nP2,Ben,Reed,1981-05-06\nP3,Cleo,Hart,1990-05-06\n"),
    ]);
    let done = imports::run_folder(&app, &files, "x", false, &actor()).await.unwrap();
    assert!(done.failure.is_none(), "{:?}", done.failure);
    let id = async |sql: &'static str| sqlx::query_scalar::<_, Uuid>(sql).fetch_one(&app.pool).await.unwrap();
    let north = id("SELECT id FROM platform.club WHERE name = 'Tidewater North'").await;
    let south = id("SELECT id FROM platform.club WHERE name = 'Tidewater South'").await;
    let ada = id("SELECT id FROM people.person WHERE first_name = 'Ada'").await;
    let ben = id("SELECT id FROM people.person WHERE first_name = 'Ben'").await;
    let cleo = id("SELECT id FROM people.person WHERE first_name = 'Cleo'").await;
    for (person, club) in [(ada, north), (ben, south), (cleo, south)] {
        sqlx::query("UPDATE people.person SET home_club_id = $2 WHERE id = $1").bind(person).bind(club).execute(&app.pool).await.unwrap();
    }
    let plan = Uuid::now_v7();
    sqlx::query("INSERT INTO catalog.plan (id, name, billing_cadence) VALUES ($1, 'Full', 'monthly')").bind(plan).execute(&app.pool).await.unwrap();
    for (person, club) in [(cleo, north), (cleo, south), (ben, south)] {
        let account = Uuid::now_v7();
        sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')")
            .bind(account)
            .bind(person)
            .bind(club)
            .execute(&app.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO memberships.membership (id, account_id, plan_id, club_id, state, starts_on) VALUES ($1, $2, $3, $4, 'active', '2024-01-01')")
            .bind(Uuid::now_v7())
            .bind(account)
            .bind(plan)
            .bind(club)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    Browser::staff(&app, "ada@example.com", &[]).await;
    Clubs { app, north, south, ada, ben, cleo }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn someone_at_one_club_sees_and_changes_that_club(pool: PgPool) {
    let c = clubs(pool).await;
    let desk = Browser::staff(&c.app, "grace@example.com", &[("Club manager", Some(vec![c.north]))]).await;
    let found = desk.get("/v1/people").await.body;
    let names: Vec<&str> = found["people"].as_array().unwrap().iter().map(|p| p["first_name"].as_str().unwrap()).collect();
    assert_eq!((names, &found["count"]), (vec!["Cleo", "Ada"], &json!(2)));
    assert_eq!(desk.get("/v1/clubs").await.body.as_array().unwrap().len(), 1);
    assert_eq!(desk.get(&format!("/v1/people/{}", c.ben)).await.status, 404);
    // Someone known at two clubs is seen without what they have at the other one.
    let cleo = desk.get(&format!("/v1/people/{}", c.cleo)).await.body;
    for list in ["memberships", "accounts"] {
        let at: Vec<&str> = cleo[list].as_array().unwrap().iter().map(|m| m["club"].as_str().unwrap()).collect();
        assert_eq!(at, ["Tidewater North"], "{list}");
    }
    let overview = desk.get("/v1/overview").await.body;
    assert_eq!((&overview["totals"]["people"], &overview["totals"]["active"]), (&json!(2), &json!(1)));
    assert_eq!(overview["clubs"].as_array().unwrap().len(), 1);
    assert_eq!(desk.get("/v1/plans").await.body[0]["live"], 1);

    let note = json!({ "body": "Called back." });
    assert_eq!(desk.post(&format!("/v1/people/{}/notes", c.ben), note.clone()).await.status, 404);
    assert_eq!(desk.post(&format!("/v1/people/{}/notes", c.ada), note).await.status, 201);
    let version: i32 = sqlx::query_scalar("SELECT version FROM people.person WHERE id = $1").bind(c.ada).fetch_one(&c.app.pool).await.unwrap();
    let move_to = async |p: Uuid, club: Uuid| {
        desk.send("PATCH", &format!("/v1/people/{p}"), Some(version.into()), Some(json!({ "home_club_id": club }))).await.status.as_u16()
    };
    assert_eq!(move_to(c.ben, c.north).await, 404);
    assert_eq!(move_to(c.ada, c.south).await, 403);
    assert_eq!(move_to(c.cleo, c.north).await, 403);
    let new = |club: Option<Uuid>| json!({ "first_name": "Dan", "last_name": "Vale", "home_club_id": club });
    assert_eq!(desk.post("/v1/people", new(None)).await.status, 422);
    assert_eq!(desk.post("/v1/people", new(Some(c.south))).await.status, 403);
    assert_eq!(desk.post("/v1/people", new(Some(c.north))).await.status, 201);

    // The log shows what was done to people there, and nothing about the rest.
    let log = desk.get("/v1/audit-log?limit=200").await.body;
    let entries = log["entries"].as_array().unwrap();
    assert!(!entries.is_empty() && entries.iter().all(|e| !e["person_id"].is_null() && e["person_id"] != json!(c.ben)));
    // What reaches every club is not for someone at one.
    for path in ["/v1/keys", "/v1/sign-in/providers", "/v1/imports"] {
        assert_eq!(desk.get(path).await.status, 403, "{path}");
    }
    assert_eq!(desk.post("/v1/exports", json!({})).await.status, 403);
    assert_eq!(desk.post("/v1/roles", json!({ "name": "Mine", "permissions": ["people.read"] })).await.status, 403);

    let everywhere = Browser::staff(&c.app, "olive@example.com", &[("Club manager", None)]).await;
    let live = async |who: &Browser, club: Uuid| {
        let r = who.get(&format!("/v1/plans?club_id={club}")).await;
        (r.status.as_u16(), r.body.as_array().map(|all| all.iter().map(|p| p["live"].as_i64().unwrap()).collect::<Vec<_>>()))
    };
    assert_eq!(everywhere.get("/v1/plans").await.body[0]["live"], 3);
    assert_eq!((live(&everywhere, c.north).await, live(&everywhere, c.south).await), ((200, Some(vec![1])), (200, Some(vec![2]))));
    assert_eq!(live(&desk, c.south).await.0, 404);
    sqlx::query("DELETE FROM memberships.membership WHERE club_id = $1").bind(c.north).execute(&c.app.pool).await.unwrap();
    assert_eq!(live(&everywhere, c.north).await, (200, Some(vec![])), "a plan that only another club has");
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_front_desk_counts_the_stock_and_never_sets_a_price(pool: PgPool) {
    let c = clubs(pool).await;
    let at = Some(vec![c.north]);
    let manager = Browser::staff(&c.app, "grace@example.com", &[("Club manager", at.clone())]).await;
    let desk = Browser::staff(&c.app, "hugo@example.com", &[("Front desk", at)]).await;
    let item = |price: i64| json!({ "club_id": c.north, "name": "Balls", "barcodes": [], "price_minor": price, "tax_rate": 0, "counted": true, "on_hand": 4 });
    let path = |id: &Value, more: &str| format!("/v1/stock/{}{more}", id.as_str().unwrap());

    assert_eq!(desk.post("/v1/stock", item(500)).await.status, 403);
    let made = manager.post("/v1/stock", item(500)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let (balls, version) = (&made.body["id"], made.body["version"].as_i64());
    assert_eq!(desk.send("PUT", &path(balls, ""), version, Some(item(1))).await.status, 403);
    let came = desk.post(&path(balls, "/movements"), json!({ "club_id": c.north, "kind": "delivery", "quantity": 6 })).await;
    assert_eq!((came.status.as_u16(), &came.body["on_hand"], &came.body["price_minor"]), (201, &json!(10), &json!(500)), "{}", came.body);
    let dearer = manager.send("PUT", &path(balls, ""), came.body["version"].as_i64(), Some(item(600))).await;
    assert_eq!((dearer.status.as_u16(), &dearer.body["price_minor"]), (200, &json!(600)), "{}", dearer.body);
    // An item ends at every club, so nobody at one club ends it.
    for who in [&desk, &manager] {
        assert_eq!(who.post(&path(balls, "/retire"), json!({})).await.status, 403);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_front_desk_sees_its_own_drawers_and_no_payments_of_the_club(pool: PgPool) {
    let c = clubs(pool).await;
    let db = &c.app.pool;
    let at = Some(vec![c.north]);
    let manager = Browser::staff(&c.app, "grace@example.com", &[("Club manager", at.clone())]).await;
    let books = Browser::staff(&c.app, "ines@example.com", &[("Finance", at.clone())]).await;
    let early = Browser::staff(&c.app, "hugo@example.com", &[("Front desk", at.clone())]).await;
    let late = Browser::staff(&c.app, "iris@example.com", &[("Front desk", at)]).await;
    let made = async |who: &Browser, path: &str, body: Value| {
        let r = who.post(path, body).await;
        assert_eq!(r.status, 201, "{path}: {}", r.body);
        r.body
    };
    let point = made(&manager, "/v1/access/points", json!({ "club_id": c.north, "name": "Front desk", "kind": "desk" })).await["id"].clone();
    // Which ways to pay a club takes is for whoever sets it up.
    for (who, status) in [(&early, 403), (&books, 403), (&manager, 200)] {
        let r = who.send("PUT", "/v1/desk/pay-methods", None, Some(json!({ "club_id": c.north, "methods": ["cash"] }))).await;
        assert_eq!(r.status, status, "{}", r.body);
    }
    let towel = json!({ "club_id": c.north, "name": "Towel", "barcodes": [], "price_minor": 500, "tax_rate": 0, "counted": false });
    let towel = made(&manager, "/v1/stock", towel).await["id"].clone();
    let account: Uuid =
        sqlx::query_scalar("SELECT id FROM billing.account WHERE person_id = $1 AND club_id = $2").bind(c.cleo).bind(c.north).fetch_one(db).await.unwrap();
    common::desk::owe(db, account, 9_000).await;

    let open = json!({ "point_id": point, "float_minor": 1_000 });
    let first = made(&early, "/v1/desk/drawers", open.clone()).await;
    let cash = |n: i64| json!([{ "method": "cash", "amount_minor": n }]);
    let sale = json!({ "club_id": c.north, "point_id": point, "lines": [{ "item_id": towel, "quantity": 1, "unit_minor": 500 }], "payments": cash(500) });
    // Everybody at this desk sells from the drawer that is open.
    made(&late, "/v1/desk/sales", sale).await;
    let paid = json!({ "club_id": c.north, "point_id": point, "person_id": c.cleo, "payments": cash(2_000) });
    let paid = made(&early, "/v1/desk/payments", paid).await;

    let drawers = format!("/v1/desk/drawers?club_id={}", c.north);
    let seen = async |who: &Browser| who.get(&drawers).await.body.as_array().unwrap().len();
    assert_eq!((seen(&early).await, seen(&late).await, seen(&manager).await, seen(&books).await), (1, 0, 1, 1));
    for who in [&early, &manager] {
        let d = &who.get(&drawers).await.body[0];
        assert_eq!((&d["taken_minor"], &d["expected_minor"]), (&json!(null), &json!(null)), "not before the count: {d}");
    }
    let again = late.post("/v1/desk/drawers", open.clone()).await;
    assert_eq!((again.status.as_u16(), &again.body["type"]), (409, &json!("drawer_open")), "{}", again.body);
    let count = |d: &Value| format!("/v1/desk/drawers/{}/count", d["id"].as_str().unwrap());
    let refused = late.post(&count(&first), json!({ "counted_minor": 3_500 })).await;
    assert_eq!(refused.status, 403, "{}", refused.body);
    let wrong = early.post(&count(&first), json!({ "counted_minor": 1 })).await;
    let why = wrong.body["detail"].as_str().unwrap();
    assert!(wrong.status == 422 && !why.contains(|c: char| c.is_ascii_digit()), "how much is missing is not said: {why}");
    let counted = early.post(&count(&first), json!({ "counted_minor": 3_500 })).await;
    assert_eq!((counted.status.as_u16(), &counted.body["expected_minor"]), (200, &json!(3_500)), "{}", counted.body);
    // The next one opens their own, and a manager may count it for them.
    let second = made(&late, "/v1/desk/drawers", open).await;
    assert_eq!((seen(&early).await, seen(&late).await, seen(&manager).await, seen(&books).await), (1, 1, 2, 2));
    let short = manager.post(&count(&second), json!({ "counted_minor": 900, "note": "Gave too much change" })).await;
    assert_eq!(short.status, 200, "{}", short.body);
    // The one that did not add up stands in a list of its own, over all clubs somebody sees, and in the log with its reason.
    for (who, theirs) in [(&manager, 1), (&books, 1), (&early, 0), (&late, 1)] {
        let off = who.get("/v1/desk/drawers?differs=true").await.body;
        assert_eq!(off.as_array().unwrap().len(), theirs, "{off}");
    }
    let off = manager.get("/v1/desk/drawers?differs=true").await.body;
    assert_eq!((&off[0]["id"], &off[0]["note"], &off[0]["club"]), (&second["id"], &json!("Gave too much change"), &json!("Tidewater North")));
    let elsewhere = Browser::staff(&c.app, "omar@example.com", &[("Finance", Some(vec![c.south]))]).await;
    let closed = async |who: &Browser| {
        let log = who.get("/v1/audit-log").await.body;
        log["entries"].as_array().unwrap().iter().filter(|e| e["action"] == "drawer.closed").cloned().collect::<Vec<_>>()
    };
    assert_eq!((closed(&books).await.len(), closed(&manager).await.len(), closed(&elsewhere).await.len()), (2, 2, 0));
    let line = &closed(&books).await[0];
    assert_eq!(
        (&line["before"]["amount_minor"], &line["after"]["amount_minor"], &line["after"]["reason"]),
        (&json!(1_000), &json!(900), &json!("Gave too much change"))
    );

    // What members paid toward their balance is the billing of the club. One member's is with that member.
    let coast = Uuid::now_v7();
    sqlx::query("INSERT INTO platform.region (id, name) VALUES ($1, 'Coast')").bind(coast).execute(db).await.unwrap();
    sqlx::query("INSERT INTO platform.club_region (club_id, region_id) VALUES ($1, $2)").bind(c.north).bind(coast).execute(db).await.unwrap();
    let page = |scope: String| format!("/v1/desk/sales/page{scope}");
    for path in [page(String::new()), page(format!("?scope=club:{}", c.north)), page(format!("?scope=region:{coast}")), "/v1/desk/sales".to_string()] {
        let kinds = async |who: &Browser| {
            let body = who.get(&path).await.body;
            let rows = body.get("rows").unwrap_or(&body).as_array().unwrap().clone();
            assert!(body.get("sums").is_none_or(Value::is_null), "no sum of the desk: {body}");
            rows.iter().map(|r| r["kind"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(kinds(&early).await, ["sale"], "{path}");
        assert_eq!(kinds(&manager).await, ["payment", "sale"], "{path}");
        assert_eq!(kinds(&books).await, ["payment", "sale"], "{path}");
    }
    // Whoever reads the billing of one club has its payments when they ask for that club or its region.
    let both = Browser::staff(&c.app, "noor@example.com", &[("Finance", Some(vec![c.north])), ("Front desk", Some(vec![c.south]))]).await;
    for (scope, rows) in [(String::new(), 1), (format!("?scope=club:{}", c.north), 2), (format!("?scope=region:{coast}"), 2)] {
        assert_eq!(both.get(&page(scope.clone())).await.body["rows"].as_array().unwrap().len(), rows, "{scope}");
    }
    let asked = early.get("/v1/desk/sales/page?where=kind:any:payment").await.body;
    assert_eq!(asked["rows"], json!([]), "asking for them brings none either");
    let one = early.get(&format!("/v1/desk/sales?person_id={}", c.cleo)).await.body;
    assert_eq!(one[0]["id"], paid["id"]);
}

async fn role(app: &App, name: &str) -> Uuid {
    sqlx::query_scalar("SELECT id FROM platform.role WHERE name = $1").bind(name).fetch_one(&app.pool).await.unwrap()
}

async fn find(b: &Browser, email: &str) -> Value {
    let all = b.get("/v1/staff").await.body;
    all.as_array().unwrap().iter().find(|s| s["email"] == email).cloned().unwrap_or_default()
}

async fn set_roles(b: &Browser, who: &Value, roles: Value) -> common::Reply {
    b.send("PATCH", &format!("/v1/staff/{}", who["id"].as_str().unwrap()), who["version"].as_i64(), Some(json!({ "roles": roles }))).await
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn nobody_can_give_more_than_they_have(pool: PgPool) {
    let c = clubs(pool).await;
    let app = &c.app;
    let ada = Browser::new(app);
    ada.link("ada@example.com").await;
    let manager = Browser::staff(app, "grace@example.com", &[("Club manager", Some(vec![c.north]))]).await;
    Browser::staff(app, "ben@example.com", &[("Front desk", Some(vec![c.south]))]).await;
    Browser::new(app).link("new@example.com").await;
    let (admin, desk, club) = (role(app, "Administrator").await, role(app, "Front desk").await, role(app, "Club manager").await);
    let give = |r: Uuid, clubs: Value| json!([{ "role_id": r, "clubs": clubs }]);

    // Not to themselves.
    let me = find(&manager, "grace@example.com").await;
    for roles in [give(admin, Value::Null), give(admin, json!([c.north])), give(club, Value::Null), give(club, json!([c.north, c.south]))] {
        assert_eq!(set_roles(&manager, &me, roles).await.status, 403);
    }
    // Not to anyone else, by invitation either.
    let new = find(&manager, "new@example.com").await;
    assert_eq!(new["state"], "waiting");
    assert_eq!(set_roles(&manager, &new, give(desk, Value::Null)).await.status, 403);
    assert_eq!(set_roles(&manager, &new, give(desk, json!([c.south]))).await.status, 403);
    let invite = json!({ "name": "Eve", "email": "eve@example.com", "way": "link", "roles": give(admin, Value::Null) });
    assert_eq!(manager.post("/v1/staff", invite).await.status, 403);
    // What they do have, they can give.
    let done = set_roles(&manager, &new, give(desk, json!([c.north]))).await;
    assert_eq!((done.status.as_u16(), &done.body["state"]), (200, &json!("active")), "{}", done.body);
    // An old copy of the page changes nothing.
    assert_eq!(set_roles(&manager, &new, json!([])).await.status, 412);
    let now = find(&ada, "new@example.com").await;
    assert_eq!(set_roles(&ada, &now, give(desk, json!([]))).await.status, 422);

    // Staff elsewhere, and people with more rights, are out of reach.
    assert_eq!(find(&manager, "ben@example.com").await, Value::Null);
    assert_eq!(set_roles(&manager, &find(&ada, "ben@example.com").await, json!([])).await.status, 404);
    let boss = find(&ada, "ada@example.com").await;
    let boss = format!("/v1/staff/{}", boss["id"].as_str().unwrap());
    assert_eq!(manager.send("PATCH", &boss, Some(1), Some(json!({ "off": true }))).await.status, 404);
    assert_eq!(manager.send("DELETE", &format!("{boss}/sessions"), None, None).await.status, 404);

    // The same for roles: someone who looks after staff everywhere cannot write themselves a better one.
    let keeper = someone(app, "staff keeper", &["staff.manage", "people.read"]).await;
    let mine = role(app, "staff keeper").await;
    let better = json!({ "name": "staff keeper", "permissions": ["staff.manage", "people.read", "export.read"] });
    assert_eq!(keeper.send("PUT", &format!("/v1/roles/{mine}"), Some(1), Some(better)).await.status, 403);
    assert_eq!(keeper.post("/v1/roles", json!({ "name": "Y", "permissions": ["export.read"] })).await.status, 403);
    let less = json!({ "name": "Front desk", "permissions": ["people.read"] });
    assert_eq!(keeper.send("PUT", &format!("/v1/roles/{desk}"), Some(1), Some(less)).await.status, 403);
    assert_eq!(keeper.send("DELETE", &format!("{boss}/sessions"), None, None).await.status, 403);
    let settings = someone(app, "settings keeper", &["settings.manage", "people.read"]).await;
    let until = chrono::Utc::now() + chrono::Duration::days(30);
    let key = json!({ "name": "K", "permissions": ["people.read", "export.read"], "expires_at": until });
    assert_eq!(settings.post("/v1/keys", key).await.status, 403);

    // Whoever may read about health can put it in a role. Only an administrator can give it to a key.
    let nurse = someone(app, "nurse", &["settings.manage", "staff.manage", "people.read", "health.read"]).await;
    let ask = |permission: &str| json!({ "name": "Forms", "permissions": [permission], "expires_at": until });
    assert_eq!(nurse.post("/v1/roles", json!({ "name": "Forms", "permissions": ["health.read"] })).await.status, 201);
    assert_eq!(nurse.post("/v1/keys", ask("people.read")).await.status, 201);
    let refused = nurse.post("/v1/keys", ask("health.read")).await;
    assert_eq!(refused.status, 403);
    assert!(refused.body["detail"].as_str().unwrap().contains("about health"), "{}", refused.body);
    assert_eq!(ada.post("/v1/keys", ask("health.read")).await.status, 201);
}

/// Whoever may change something but not see it cannot do the work. Saving the role puts that right, and nothing else does.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn saving_a_role_adds_what_its_permissions_cannot_do_without(pool: PgPool) {
    let c = clubs(pool).await;
    let app = &c.app;
    let ada = Browser::new(app);
    ada.link("ada@example.com").await;
    for (permission, reads) in auth::SEEN_WITH {
        let terms = json!({ "name": format!("Only {permission}"), "permissions": [permission] });
        let made = ada.post("/v1/roles", terms).await;
        let mut all: Vec<&str> = reads.iter().copied().chain([*permission]).collect();
        all.sort();
        assert_eq!((made.status.as_u16(), &made.body["permissions"]), (201, &json!(all)), "{}", made.body);
        let noted: Value =
            sqlx::query_scalar("SELECT after FROM platform.audit_log WHERE action = 'role.added' ORDER BY id DESC LIMIT 1").fetch_one(&app.pool).await.unwrap();
        assert_eq!(noted["permissions"], json!(all));
    }
    // What is only looked at brings nothing.
    let looks = ada.post("/v1/roles", json!({ "name": "Looks", "permissions": ["billing.read"] })).await;
    assert_eq!(looks.body["permissions"], json!(["billing.read"]));

    // A role from before keeps to what it was given until somebody saves it.
    let held: Uuid = sqlx::query_scalar("SELECT id FROM memberships.membership WHERE club_id = $1").bind(c.north).fetch_one(&app.pool).await.unwrap();
    let preview = format!("/v1/memberships/{held}/changes/preview");
    let sells = someone(app, "changes only", &["memberships.write"]).await;
    assert_eq!(sells.post(&preview, json!({ "kind": "cancel" })).await.status, 403);
    let id = role(app, "changes only").await;
    let terms = json!({ "name": "changes only", "permissions": ["memberships.write"] });
    let saved = ada.send("PUT", &format!("/v1/roles/{id}"), Some(1), Some(terms)).await;
    assert_eq!((saved.status.as_u16(), &saved.body["permissions"]), (200, &json!(["memberships.read", "memberships.write"])), "{}", saved.body);
    let seen = sells.post(&preview, json!({ "kind": "cancel" })).await;
    assert_eq!(seen.status, 200, "{}", seen.body);

    // Nobody adds what they do not have by saving a role.
    let keeper = someone(app, "keeps roles", &["staff.manage", "people.write"]).await;
    assert_eq!(keeper.post("/v1/roles", json!({ "name": "Edits", "permissions": ["people.write"] })).await.status, 403);

    // A key that adds people need not see them.
    let until = chrono::Utc::now() + chrono::Duration::days(30);
    let made = ada.post("/v1/keys", json!({ "name": "Form", "permissions": ["people.write"], "expires_at": until })).await;
    assert_eq!((made.status.as_u16(), &made.body["permissions"]), (201, &json!(["people.write"])), "{}", made.body);
    assert_eq!(Client::new(app).with("x-api-key", made.body["key"].as_str().unwrap()).get("/v1/people").await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn the_roles_harbor_begins_with_lack_nothing_to_see(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[("Administrator", None)]).await;
    let roles = async || ada.get("/v1/roles").await.body["roles"].as_array().unwrap().clone();
    let can = |r: &Value| r["permissions"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect::<BTreeSet<_>>();
    let before = roles().await;
    for r in before.iter().filter(|r| r["everything"] == false) {
        let terms = json!({ "name": r["name"], "about": r["about"], "permissions": r["permissions"] });
        let saved = ada.send("PUT", &format!("/v1/roles/{}", r["id"].as_str().unwrap()), r["version"].as_i64(), Some(terms)).await;
        assert_eq!(saved.status, 200, "{}", saved.body);
    }
    let after = roles().await;
    assert_eq!(after.iter().filter(|r| r["everything"] == false).count(), BUILT_IN.len());
    for (was, now) in before.iter().zip(&after) {
        assert_eq!((&was["name"], can(was)), (&now["name"], can(now)));
    }
}

/// Setting up a desk takes seeing the desks and what is sold there, and nobody who came in, bought or works there.
#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn whoever_sets_up_the_desks_sees_them_at_their_clubs(pool: PgPool) {
    let c = clubs(pool).await;
    let app = &c.app;
    sqlx::query("INSERT INTO platform.role (name, permissions) VALUES ('Sets up', '{access.manage}')").execute(&app.pool).await.unwrap();
    let ada = Browser::new(app);
    ada.link("ada@example.com").await;
    for club in [c.north, c.south] {
        assert_eq!(ada.post("/v1/access/points", json!({ "club_id": club, "name": "Side desk", "kind": "desk" })).await.status, 201);
        let item = json!({ "club_id": club, "name": "Water", "barcodes": [], "price_minor": 200, "tax_rate": 0, "counted": true, "on_hand": 4 });
        let made = ada.post("/v1/stock", item).await;
        assert_eq!(made.status, 201, "{}", made.body);
    }
    let ben = Browser::staff(app, "setup@example.com", &[("Sets up", Some(vec![c.north]))]).await;
    let points = ben.get("/v1/access/points").await;
    assert_eq!(points.status, 200, "{}", points.body);
    let points = points.body.as_array().unwrap().clone();
    assert!(!points.is_empty() && points.iter().all(|p| p["club_id"] == json!(c.north)), "{points:?}");
    let stock = ben.get("/v1/stock/page").await.body;
    let rows = stock["rows"].as_array().unwrap();
    assert!(rows.len() == 1 && rows[0]["item"]["club_id"] == json!(c.north), "{stock}");
    assert_eq!(rows[0]["item"]["sold_lately"], json!(0), "how much is sold is not for them");
    assert_eq!(ben.get("/v1/stock/marks").await.status, 200);
    let item = rows[0]["item"]["id"].as_str().unwrap();
    for path in [
        format!("/v1/stock?club_id={}", c.north),
        format!("/v1/stock/{item}/movements?club_id={}", c.north),
        "/v1/desk/entries".into(),
        "/v1/desk/sales".into(),
        "/v1/people".into(),
    ] {
        assert_eq!(ben.get(&path).await.status, 403, "{path}");
    }

    // A key is not a person who sets up a desk. It sees the lists with the permission of the desk, as it always did.
    let (sets, works) = (common::with_key(app, &["access.manage"]).await, common::with_key(app, &["desk.use"]).await);
    for path in ["/v1/access/points", "/v1/stock/page", "/v1/stock/marks"] {
        assert_eq!(sets.get(path).await.status, 403, "{path}");
        assert_eq!(works.get(path).await.status, 200, "{path}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn there_is_always_an_administrator(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let ben = Browser::staff(&app, "ben@example.com", &[("Administrator", None)]).await;
    let (a, b) = (find(&ada, "ada@example.com").await, find(&ada, "ben@example.com").await);
    // Two administrators take the role from each other at the same moment. One of them stays.
    let (x, y) = tokio::join!(set_roles(&ada, &b, json!([])), set_roles(&ben, &a, json!([])));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM platform.administrator").fetch_one(&app.pool).await.unwrap();
    assert_eq!(left, 1, "{} {}", x.body, y.body);
    assert!(x.status == 200 || y.status == 200);

    let (last, email) = if x.status == 200 { (&ada, "ada@example.com") } else { (&ben, "ben@example.com") };
    let me = find(last, email).await;
    let r = set_roles(last, &me, json!([])).await;
    assert_eq!(r.status, 409, "{}", r.body);
    let path = format!("/v1/staff/{}", me["id"].as_str().unwrap());
    assert_eq!(last.send("PATCH", &path, me["version"].as_i64(), Some(json!({ "off": true }))).await.status, 409);
    let admin = role(&app, "Administrator").await;
    assert_eq!(last.send("DELETE", &format!("/v1/roles/{admin}"), None, None).await.status, 409);
    let weak = json!({ "name": "Weak", "permissions": ["people.read"] });
    assert_eq!(last.send("PUT", &format!("/v1/roles/{admin}"), Some(1), Some(weak)).await.status, 409);
    // The database says so by itself too.
    for sql in ["DELETE FROM platform.role_grant", "UPDATE platform.staff_user SET disabled_at = now()", "UPDATE platform.role SET everything = false"] {
        let e = sqlx::query(sql).execute(&app.pool).await.unwrap_err();
        assert_eq!(e.as_database_error().unwrap().code().unwrap(), "HB001", "{sql}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn access_that_is_taken_away_is_gone_at_once(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let ben = Browser::staff(&app, "ben@example.com", &[("Front desk", None)]).await;
    assert_eq!(ben.get("/v1/people").await.status, 200);
    let desk = format!("/v1/roles/{}", role(&app, "Front desk").await);
    let terms = |p: &str| Some(json!({ "name": "Front desk", "permissions": [p] }));
    assert_eq!(ada.send("PUT", &desk, Some(1), terms("desk.use")).await.status, 200);
    assert_eq!(ben.get("/v1/people").await.status, 403);
    assert_eq!(ada.send("PUT", &desk, Some(1), terms("people.read")).await.status, 412);
    assert_eq!(ada.send("DELETE", &desk, None, None).await.status, 409);

    let who = find(&ada, "ben@example.com").await;
    let path = format!("/v1/staff/{}", who["id"].as_str().unwrap());
    let off = ada.send("PATCH", &path, who["version"].as_i64(), Some(json!({ "off": true }))).await;
    assert_eq!((off.status.as_u16(), &off.body["state"], &off.body["open_sessions"]), (200, &json!("off"), &json!(0)));
    assert_eq!(ben.get("/v1/session").await.status, 401);
    // Not with a new link either, until they are let in again.
    let (token, _) = auth::sign_in_link(&app.pool, "ben@example.com", "Ben").await.unwrap();
    assert_eq!(ben.post("/v1/session", json!({ "token": token })).await.status, 403);
    let on = ada.send("PATCH", &path, off.body["version"].as_i64(), Some(json!({ "off": false }))).await;
    assert_eq!(on.body["state"], "active");
    ben.link("ben@example.com").await;
    assert_eq!(ada.send("DELETE", &format!("{path}/sessions"), None, None).await.status, 200);
    assert_eq!(ben.get("/v1/session").await.status, 401);
    let log = ada.get("/v1/audit-log?limit=200").await.body.to_string();
    for action in ["role.changed", "staff.off", "staff.on", "staff.signed_out", "session.started", "staff.first_administrator"] {
        assert!(log.contains(action), "{action}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_key_is_shown_once_and_keeps_to_its_clubs(pool: PgPool) {
    let c = clubs(pool).await;
    let ada = Browser::new(&c.app);
    ada.link("ada@example.com").await;
    let body = json!({ "name": "Website", "permissions": ["people.read"], "clubs": [c.north], "expires_at": "2999-01-01T00:00:00Z" });
    let cookie = format!("harbor={}", ada.token());
    let once = Client::new(&c.app).with("cookie", &cookie).with("x-harbor-request", "1").with("idempotency-key", "k1");
    let made = once.send("POST", "/v1/keys", Some(body.clone())).await;
    assert_eq!(made.status, 201, "{}", made.body);
    let key = made.body["key"].as_str().unwrap().to_string();
    // A repeat finds the same key, and does not say it again.
    let again = once.send("POST", "/v1/keys", Some(body)).await;
    assert_eq!((again.status.as_u16(), &again.body["id"], &again.body["key"]), (201, &made.body["id"], &Value::Null));
    let kept: String = sqlx::query_scalar("SELECT string_agg(t::text, ' ') FROM platform.request_key t").fetch_one(&c.app.pool).await.unwrap();
    assert!(!kept.contains(&key));

    let program = Client::new(&c.app).with("x-api-key", &key);
    assert_eq!(program.get("/v1/people").await.body["count"], 2);
    assert_eq!(program.get(&format!("/v1/people/{}", c.ben)).await.status, 404);
    let listed = ada.get("/v1/keys").await;
    assert!(listed.body[0]["last_used_at"].is_string());
    assert!(!String::from_utf8(listed.bytes).unwrap().contains(&key));
    assert_eq!(ada.send("DELETE", &format!("/v1/keys/{}", made.body["id"].as_str().unwrap()), None, None).await.status, 200);
    assert_eq!(program.get("/v1/people").await.status, 401);

    // A key never decides who comes in, whatever it was given.
    let all = common::with_key(&c.app, auth::PERMISSIONS).await;
    let new = json!({ "name": "X", "permissions": ["people.read"] });
    for path in ["/v1/keys", "/v1/roles"] {
        assert_eq!(all.send("POST", path, Some(new.clone())).await.status, 403, "{path}");
    }
    assert_eq!(all.send("POST", "/v1/staff", Some(json!({ "name": "X", "email": "x@example.com", "way": "link" }))).await.status, 403);
    for (field, bad) in [
        ("expires_at", json!("2001-01-01T00:00:00Z")),
        ("permissions", json!([])),
        ("permissions", json!(["all"])),
        ("clubs", json!([])),
        ("clubs", json!([NOBODY])),
    ] {
        let mut body = new.clone();
        body[field] = bad;
        let r = ada.post("/v1/keys", body).await;
        assert_eq!((r.status.as_u16(), &r.body["field"]), (422, &json!(field)));
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_session_a_key_and_anything_else_never_pass_for_each_other(pool: PgPool) {
    let app = app(pool);
    let ada = Browser::staff(&app, "ada@example.com", &[]).await;
    let made = ada.post("/v1/keys", json!({ "name": "Website", "permissions": ["people.read"] })).await;
    let (key, session) = (made.body["key"].as_str().unwrap().to_string(), ada.token());
    for (header, value) in [
        ("x-api-key", session.clone()),
        ("cookie", format!("harbor={key}")),
        ("authorization", format!("Bearer {key}")),
        ("authorization", format!("Bearer {session}")),
        ("cookie", format!("harbor-door={session}")),
        ("cookie", format!("harbor-member={session}")),
    ] {
        assert_eq!(Client::new(&app).with(header, &value).get("/v1/people").await.status, 401, "{header}");
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_coach_sees_only_what_is_theirs(pool: PgPool) {
    let t = Town::new(pool).await;
    Browser::staff(&t.app, "ada@example.com", &[]).await;
    let maya = Browser::staff(&t.app, "maya@example.com", &[("Coach", None)]).await;
    let nobody = maya.get("/v1/my-day").await;
    assert_eq!((nobody.status.as_u16(), &nobody.body["instructor"]), (200, &Value::Null));
    sqlx::query("UPDATE bookings.instructor SET staff_user_id = (SELECT id FROM platform.staff_user WHERE email = 'maya@example.com') WHERE id = $1::uuid")
        .bind(&t.coaches[0])
        .execute(&t.app.pool)
        .await
        .unwrap();
    let mine = t.add(&at(1, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[0] }] })).await;
    let theirs = t.add(&at(1, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[1] }] })).await;
    let person = t.members(1).await[0];
    let place = t.made("/v1/bookings", json!({ "session_id": id(&mine), "person_id": person })).await;

    let path = |s: &Value| format!("/v1/schedule/sessions/{}", id(s));
    let day = maya.get(&format!("/v1/my-day?date={}", &at(1, "")[..10])).await.body;
    assert_eq!((day["sessions"].as_array().unwrap().len(), &day["sessions"][0]["id"]), (1, &mine["id"]));
    assert_eq!(maya.get(&path(&mine)).await.body["roster"].as_array().unwrap().len(), 1);
    let marks = json!({ "marks": [{ "booking_id": place["id"], "state": "attended" }] });
    let here = maya.post(&format!("{}/attendance", path(&mine)), marks.clone()).await;
    assert_eq!(here.status, 200, "{}", here.body);

    // Nothing of anybody else, and nothing but looking and checking in.
    assert_eq!(maya.get(&path(&theirs)).await.status, 404);
    assert_eq!(maya.post(&format!("{}/attendance", path(&theirs)), marks).await.status, 404);
    for path in [
        format!("/v1/my-day?instructor_id={}", t.coaches[1]),
        format!("/v1/schedule?club_id={}&from={}&to={}", t.club, &at(0, "")[..10], &at(6, "")[..10]),
        "/v1/instructors".into(),
        format!("/v1/instructors/{}", t.coaches[0]),
        format!("/v1/payroll?club_id={}&from={}&to={}", t.club, &at(0, "")[..10], &at(6, "")[..10]),
        "/v1/people".into(),
        format!("/v1/people/{person}"),
        format!("/v1/people/{person}/bookings"),
    ] {
        assert_eq!(maya.get(&path).await.status, 403, "{path}");
    }
    assert_eq!(maya.post(&format!("{}/cancel", path(&mine)), json!({ "reason": "Ill" })).await.status, 403);
    assert_eq!(maya.post("/v1/bookings", json!({ "session_id": id(&mine), "person_id": person })).await.status, 403);

    // Cover is theirs to take, and not to give to somebody else.
    let free = t.add(&at(2, "09:00"), json!({ "staff": [{ "instructor_id": t.coaches[1] }] })).await;
    let cover = t.made(&format!("{}/cover", path(&free)), json!({ "instructor_id": t.coaches[1] })).await;
    let take = format!("/v1/cover/{}/take", id(&cover));
    assert_eq!(maya.get(&path(&free)).await.status, 404);
    let given = maya.post(&take, json!({ "instructor_id": t.coaches[2] })).await;
    let missing = maya.post(&format!("/v1/cover/{NOBODY}/take"), json!({ "instructor_id": t.coaches[2] })).await;
    assert_eq!((given.status.as_u16(), &given.body), (404, &missing.body));
    let taken = maya.post(&take, json!({ "instructor_id": t.coaches[0] })).await;
    assert_eq!(taken.status, 200, "{}", taken.body);
    assert_eq!(maya.get(&path(&free)).await.status, 200);

    // Someone who left teaches nothing.
    sqlx::query("UPDATE bookings.instructor SET state = 'left' WHERE id = $1::uuid").bind(&t.coaches[0]).execute(&t.app.pool).await.unwrap();
    assert_eq!(maya.get(&path(&mine)).await.status, 404);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_manager_of_one_club_changes_the_schedule_there(pool: PgPool) {
    let t = Town::new(pool).await;
    Browser::staff(&t.app, "ada@example.com", &[]).await;
    let grace = Browser::staff(&t.app, "grace@example.com", &[("Schedule manager", Some(vec![t.club]))]).await;
    let ask = |club: Uuid| json!({ "activity_id": t.class, "club_id": club, "starts_local": at(3, "09:00"), "publish": true });
    let made = grace.post("/v1/schedule/sessions", ask(t.club)).await;
    assert_eq!(made.status, 201, "{}", made.body);
    assert_eq!(grace.post("/v1/schedule/sessions", ask(t.other)).await.status, 403);
    let away = t.made("/v1/schedule/sessions", ask(t.other)).await;
    let cancel = |s: &Value| format!("/v1/schedule/sessions/{}/cancel", id(s));
    // The same answer as for one that does not exist, so an id tells nothing.
    let refused = grace.post(&cancel(&away), json!({ "reason": "Ill" })).await;
    let missing = grace.post(&cancel(&json!({ "id": NOBODY })), json!({ "reason": "Ill" })).await;
    assert_eq!((refused.status.as_u16(), &refused.body), (404, &missing.body));
    assert_eq!(grace.post(&cancel(&made.body), json!({ "reason": "Ill" })).await.status, 200);

    // What other clubs share is not theirs to change: a coach who teaches at both, and what every club offers.
    let coach = t.get(&format!("/v1/instructors/{}", t.coaches[0])).await;
    let body = json!({ "name": "New name", "club_ids": [t.club] });
    assert_eq!(grace.send("PUT", &format!("/v1/instructors/{}", t.coaches[0]), coach["version"].as_i64(), Some(body)).await.status, 403);
    let class = json!({ "group_id": t.group, "kind": "class", "name": "Row", "minutes": 60, "capacity": 5, "club_id": t.club });
    assert_eq!(grace.send("PUT", &format!("/v1/activities/{}", t.class), Some(1), Some(class)).await.status, 403);
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn a_league_of_another_club_is_as_good_as_not_there(pool: PgPool) {
    let t = Town::new(pool).await;
    Browser::staff(&t.app, "ada@example.com", &[]).await;
    // Planning a game changes the schedule. Who plays in a team is a matter of bookings.
    someone(&t.app, "planner", &["schedule.write"]).await;
    someone(&t.app, "desk", &["bookings.write"]).await;
    let planner = Browser::staff(&t.app, "grace@example.com", &[("planner", Some(vec![t.club]))]).await;
    let desk = Browser::staff(&t.app, "ben@example.com", &[("desk", Some(vec![t.club]))]).await;
    let mut paths = Vec::new();
    for club in [t.club, t.other] {
        let (first, last) = (at(-2, ""), at(25, ""));
        let season = json!({ "club_id": club, "kind": "league", "name": "Winter", "starts_on": first[..10], "ends_on": last[..10], "state": "published" });
        let season = t.made("/v1/seasons", season).await;
        let league = json!({ "season_id": season["id"], "activity_id": t.class, "name": "Futsal", "capacity": 20, "team_size": 2, "timing": "rolling", "state": "published" });
        let league = format!("/v1/programs/{}", id(&t.made("/v1/programs", league).await));
        t.made(&format!("{league}/teams"), json!({ "name": "Rovers" })).await;
        let teams = t.made(&format!("{league}/teams"), json!({ "name": "Tide" })).await;
        let game = json!({ "home_team_id": teams[0]["id"], "away_team_id": teams[1]["id"], "starts_local": at(1, "19:00") });
        paths.push((format!("{league}/games"), game, format!("{league}/teams"), format!("/v1/teams/{}/invites", id(&teams[0]))));
    }
    let person = t.members(1).await[0];
    let (team, invite) = (json!({ "name": "Gulls" }), json!({ "person_id": person }));
    let [(games, game, teams, invites), (far_games, far_game, far_teams, far_invites)] = &paths[..] else { unreachable!() };
    let nothing = |path: &str| format!("/v1/{path}").replace("{}", NOBODY);
    for (who, body, theirs, missing) in [
        (&planner, far_game, far_games, nothing("programs/{}/games")),
        (&desk, &team, far_teams, nothing("programs/{}/teams")),
        (&desk, &invite, far_invites, nothing("teams/{}/invites")),
    ] {
        let (theirs, missing) = (who.post(theirs, body.clone()).await, who.post(&missing, body.clone()).await);
        assert_eq!((theirs.status.as_u16(), &theirs.body), (404, &missing.body));
    }
    assert_eq!(desk.post(games, game.clone()).await.status, 403);
    for (who, path, body) in [(&planner, games, game), (&desk, teams, &team), (&desk, invites, &invite)] {
        let r = who.post(path, body.clone()).await;
        assert_eq!(r.status, 201, "{path}: {}", r.body);
    }
}

#[sqlx::test(migrator = "harbor::db::MIGRATIONS")]
async fn staff_book_whoever_they_can_see(pool: PgPool) {
    let t = Town::new(pool).await;
    Browser::staff(&t.app, "ada@example.com", &[]).await;
    let desk = Browser::staff(&t.app, "grace@example.com", &[("Front desk", Some(vec![t.club]))]).await;
    let (member, away) = (t.people(1, "1990-01-01", true).await[0], t.people(1, "1990-01-01", false).await[0]);
    sqlx::query("UPDATE people.person SET home_club_id = $2 WHERE id = $1").bind(away).bind(t.other).execute(&t.app.pool).await.unwrap();
    let session = id(&t.add(&at(3, "09:00"), json!({})).await);
    let (activity, coach) = (&t.class, &t.coaches[0]);
    let book = |p: &str| json!({ "session_id": session, "person_id": p, "reason": "A trial" });
    let check = |p: &str| format!("/v1/bookings/check?session_id={session}&person_id={p}");

    let ask = async |p: &str| {
        let private =
            json!({ "activity_id": activity, "club_id": t.club, "instructor_id": coach, "person_id": p, "starts_local": at(4, "09:00"), "reason": "x" });
        let rental = json!({ "space_id": t.room, "person_id": p, "purpose": "Party", "starts_local": at(5, "09:00"), "minutes": 60 });
        [
            desk.get(&format!("/v1/people/{p}")).await,
            desk.get(&format!("/v1/people/{p}/bookings")).await,
            desk.get(&check(p)).await,
            desk.post("/v1/bookings", book(p)).await,
            desk.post("/v1/appointments", private).await,
            desk.post("/v1/rentals", rental).await,
            desk.post("/v1/bookings", json!({ "session_id": session, "person_id": member, "booked_by_id": p })).await,
        ]
    };
    let (theirs, missing) = (ask(&away.to_string()).await, ask(NOBODY).await);
    for (n, (one, other)) in theirs.iter().zip(&missing).enumerate() {
        assert_eq!((one.status.as_u16(), &one.body), (404, &other.body), "request {n}");
        assert_eq!(one.body, theirs[0].body, "request {n} says something else than the page of the person");
    }
    let own = desk.post("/v1/bookings", json!({ "session_id": session, "person_id": member })).await;
    assert_eq!(own.status, 201, "{}", own.body);

    // Once they pay at this club too, their page opens here and they can be booked.
    sqlx::query("INSERT INTO billing.account (id, person_id, club_id, currency) VALUES ($1, $2, $3, 'USD')")
        .bind(Uuid::now_v7())
        .bind(away)
        .bind(t.club)
        .execute(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(desk.get(&format!("/v1/people/{away}")).await.status, 200);
    let now = desk.post("/v1/bookings", book(&away.to_string())).await;
    assert_eq!(now.status, 201, "{}", now.body);
}
