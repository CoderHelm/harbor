# Adding a route

Every route says which permission it takes, and at which clubs. The server checks both. Hiding a button on a screen protects nothing.

## 1. Register the route with `routes!`

A handler has `#[utoipa::path(...)]` with an `operation_id` and is added with `.routes(routes!(...))`. That puts it in the description of the API, and from there into the test below. A route added with `.route(...)` is in neither, and a test refuses it unless it is listed with the reason.

## 2. Check the permission first

The handler takes a `Caller` and asks before it reads the body for mistakes or looks anything up. Otherwise a refusal tells someone what exists.

A handler that takes `Json<T>` answers `422` to a body it cannot read before it is asked anything. Take `body: Sent<T>` from `error.rs` instead, and write `let Json(body) = body?;` after the permission. When the permission depends on the body, ask `need_any` before it and `need_at` after it. A test sends every changing route an empty request, and fails when somebody without the permission gets anything but a refusal.

| The route is about | Ask with |
| --- | --- |
| All clubs, such as settings or something every club shares | `caller.need("x.write")?` |
| A club named in the body or the query | `caller.need_at("x.write", body.club_id)?` |
| A record that belongs to a club | `caller.need_any(&["x.write"])?`, then read the record, then at once `caller.need_of("x.write", record.club_id, "session")?` |
| A person | `let id = people::known_at(tx, id, &caller.clubs("x.write")?).await?`. They are known at their home club, where they pay, where they hold a membership, and where their plan works |
| A list | `let clubs = caller.clubs("x.read")?` and filter by it in the SQL. `None` is every club |

`need_of` answers `404` with the words of a record that is not there. So nobody learns which ids exist, and nothing else is said about the record before it, such as that it was cancelled.

Four mistakes to look for:

- `need_any` alone is never enough. It says that someone may do this somewhere, and not here.
- A change checks the club the record has now as well as the club it is moved to.
- A record at several clubs needs the permission at each of them before what they share is changed.
- An id in the body is a record too. A person, a plan or a room named there has to be one the caller can reach, or a caller learns about another club through it. For a person ask `people::seen`, or `people::known_at` with the clubs where they may be changed. Both follow the rule that opens the page of a person, so whoever staff can see they can book, and nobody else.

Something that cannot be undone, or that gives access or money away, also asks `caller.just_proved()?`, which wants a sign in from the last ten minutes. A key passes that, so where a key must never do it, ask `caller.proved_person()?` instead, or `caller.person()?` when an older sign in is good enough.

A key stands for a program and never for a person. Whatever takes money from somebody, gives it back, or changes what they owe or agreed to asks `caller.person()?` in its first line, before it looks at a permission, begins a change or asks anything outside. When that leaves a permission with nothing for a key, it goes in `NEVER_FOR_A_KEY` in `auth.rs`. What a key can still do with money is named in `tests/roles.rs`, with why.

Before you ask for less than that, look for another way to the same change, such as an import, a merge or a second route, and give all of them the same check. What has to hold whoever writes the row, such as telling an email that there is another one, is a trigger.

A route for members, under `/v1/me`, finds only what belongs to the clubs of the app that asks: `me.site.at()` in a query, `me.site.shows(club)` for one record. Say in `no_member_route_reaches_past_the_clubs_of_the_app` in `tests/developers.rs` how it keeps to them. A route that is not in that list fails the test.

Money has two rules more. Approving, starting or resuming a run, approving a write off, changing the payment provider, changing the steps for a debt and changing who shares a bill ask `proved_person`. Where the same person may not do both halves, compare `auth::behind`, so that a key does not stand in for whoever made it.

A new permission goes in `PERMISSIONS` in `auth.rs`, in the table in [the API page](spec/04-api-and-events.md), in the roles of a migration where it belongs, and with words people understand in `web/src/pages/settings/rights.ts`.

## 3. Add the route to `tests/routes`

Each area has a file in `crates/harbor-server/tests/routes`. A new area adds its file and names it in `mod.rs`. A line is the operation, what it asks for, and a body the handler can read. For a GET it is the query.

```rust
("addSpace", May("schedule.write", Named), json!({ "club_id": NOBODY, "kind": "x", "name": "x" })),
("cancelSession", May("schedule.write", Its), json!({ "reason": "x" })),
("addLevel", May("schedule.write", Every), json!({ "group_id": NOBODY, "name": "x" })),
```

`Any` takes one of several permissions, `Both` takes two, and `Bills` is for a change about the billing of a whole club, for which a person also needs to see it. What only a person may do is written `person(...)`:

```rust
("changeBillingRun", person(May("billing.write", Its)), json!({ "action": "start" })),
```

`cargo test --test roles` fails for a route without a line. For each line it signs in and asks as

- someone who is not signed in, and someone without a role
- someone with every permission but this one
- someone with this permission at every club
- someone with this permission at one club
- a key that was given everything, which is refused where the line says `person(...)` and nowhere else

| Written as | Someone with it at one club |
| --- | --- |
| `Every` | Is refused |
| `Named` | Is refused, as the line names another club. Put `NOBODY` where the club goes |
| `Its` | Gets past the first question. The record decides the rest |

A route that changes something also goes in one of two lists. `NEEDS_KEY` in `change.rs` is for what moves money or changes what somebody owes, so it is refused without an `Idempotency-Key`. `FREE` in `tests/keys.rs` is for the rest. A field that is a secret is a `change::Secret`, which is shown once and not kept. `cargo test --test keys` fails for a route in neither list.

A route for members or for a club's website is `ItsOwnKey`. The test asks for it without a key and as staff who may do everything, and both have to get `401`. What a member may see there is tried in `tests/developers.rs`.

Then place the operation in `tests/routes/who.rs`, beside the others that the same roles need for their work. The test asks for every route as every role Harbor begins with, and fails for a route that is missing there or that a role may use and should not. A route about one member's money asks for `accounts.read`, and a list, a total or anything else about a club for `billing.read`.

## 4. Test the club of a record

The table asks for a record that does not exist, so it cannot see whether `Its` looks at the club. That takes a test of its own, with two clubs: someone with the permission at the first one works there, and gets for the same thing at the second the very answer an id that does not exist gets. `a_manager_of_one_club_changes_the_schedule_there` in `tests/roles.rs` is one to copy, and `the_money_of_another_club_is_not_there` in `tests/billing_clubs.rs` does it for every record of an area at once. For a list, check that nothing of the second club is in it, counts and totals included.

## 5. Hide what a person may not use

A page names what it `needs` in `web/src/areas.tsx`, and with `below` what a page under it needs instead. The menu shows what somebody may open: `web/e2e/roles.spec.ts` compares the two for every role Harbor begins with, and a page that is hidden while its data is open needs its reason there. A button inside a page asks `useMay("x.write")`, or `everywhere(session, "x.write")` for what every club shares.
