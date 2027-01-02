# 11. Building on Harbor

A club can put Harbor inside its own website or app, or let somebody else build one. This page says who may call the API, how each of them proves who they are, and what each can never reach.

## Who calls

| Caller | Carries | May reach | Lives in |
| --- | --- | --- | --- |
| A server of the club or a partner | A secret key in `X-Api-Key`, with named permissions | The routes its permissions name | A server, never a browser |
| A website or app, with nobody signed in | A publishable key in `X-Harbor-Key` | `/v1/public/...` and nothing else | Anywhere. It is not a secret |
| A member, in anybody's website or app | A short access token in `Authorization: Bearer` | `/v1/me/...` and nothing else | The member's browser or phone |
| Staff | The back office cookie | Everything their role allows | Harbor's own address |

Each kind of caller is its own type in the code. A route for staff reads only the cookie and `X-Api-Key`, a route for members reads only the bearer token, and a public route reads only the publishable key. There is no code that turns one into another, so a member token on a staff route is the same as no token at all.

## Apps

An **app** is one website or phone app that the club lets in. Staff with `settings.manage` register it, after a sign in from the last ten minutes. A secret key can list apps but not add or change one. It has:

- a **publishable key** that starts with `hbp_`. It is also the app's `client_id` when members sign in. It can be read in the page's source and that is fine: it opens only what the club shows everybody. It is stored as it is, and shown again at any time;
- **allowed origins**, such as `https://www.example.com`. Exact, with no wildcards;
- **redirect addresses** members come back to after signing in. Exact, letter by letter;
- **what it may ask members for**: `profile`, `bookings`, `membership`, `documents`, `billing`;
- the **clubs** it shows, or every club;
- whether **new people may join** through it.

Switching an app off ends its key and every sign-in made through it at once.

### What allowed origins do, and what they do not

A browser always says which site a request comes from, and cannot be made to lie by a page. So another website cannot use a copied key in its visitors' browsers. A program that is not a browser can claim any origin or none. That is why the key opens public data only, and why the limits below count by key and by address.

Answers carry `Access-Control-Allow-Origin` with the one origin that asked, never `*`, and never `Access-Control-Allow-Credentials`. Nothing on these routes reads a cookie. Staff routes answer no other origin at all.

## Members signing in

OAuth 2.1, authorization code with PKCE, for apps that hold no secret.

1. The website or app opens `/v1/oauth/authorize` on Harbor's own page, with the `S256` challenge.
2. The member types an email address there, and a worker sends a code to it if there is a reason to.
3. The member types the code from the email on the same page.
4. Harbor goes back to the exact address of the app, with a code that works once.
5. The app sends that code to `/v1/oauth/token`, with the verifier.
6. Harbor answers with an access token for 10 minutes and a refresh token.

- The email address and the code are typed only on Harbor's own page. The app never sees them. The page cannot be put in a frame.
- **`state`, `S256` and an exact redirect address are required.** When the app or the address is not known, Harbor shows an error and sends nobody anywhere.
- An authorization code lasts one minute and works once. Used twice, the sign-in made with it ends.
- **An access token** lasts ten minutes. It is a random value looked up on every request and not a signed document, so signing out works at once.
- **A refresh token** works once and is replaced each time. Using an old one again ends the whole sign-in, because it means two holders have it. A sign-in ends after 30 days without use, and after 90 days in any case.
- Only hashes of tokens and codes are stored.
- Signing out ends the sign-in on the server. A member sees every place they are signed in and can end any of them. Staff see the same on the member's page and can end all of them.
- **A sign-in lasts only as long as what it stood on.** It ends in the same transaction when the email it was opened with ends or changes, when the record is closed or made one with another, when the record says child, and when a right the member held for somebody ends early. The tables themselves see to it, so an import does the same as a person at the desk. A right that ends on its own date needs nothing: every request looks at the date.
- Every step of signing in names, in one statement, the state it expects. A code proves the email it was sent to and no other, and a proven attempt keeps its email.
- A member's sign-in shares nothing with staff: other tables, other tokens, other routes, other pages. A person who is both has two.

### Why an email code, and why not the staff directory

The staff directory on AWS is an Amazon Cognito pool where nobody can sign up, everybody has an authenticator app, and the gateway turns its tokens into staff sessions. Putting members in it would tear down that wall. A second pool would need the API to reach Cognito, and the API has no way to the internet. So Harbor keeps member sign-in itself: a code by email, sent by the functions that already send the club's messages.

**Passkeys** are the next step and are not built. They belong on the same page of Harbor's, tied to its address, and nothing in the flow above changes for an app when they arrive.

### Never telling who is a member

The page says the same thing for every address: "If this address can sign in, a code is on its way." It is answered before anything is looked up. A worker looks later, so there is no difference in time either. If there is no member with that address:

- an app where new people may join gets a code sent all the same, and after the code is proven asks for a name and a birth date;
- any other app gets nothing sent.

A code has eight digits, lasts ten minutes and allows five tries. Five codes can be asked for in fifteen minutes from one place for one address, and twenty in an hour for one address from everywhere. So a guesser has at best one chance in a million each hour.

When a family shares one address, the page asks which adult it is, after the code is proven. Children do not sign in. The adults responsible for them act for them.

### From the club's current system

While a club is [connected](13-connected.md) to its current system, members who are signed in there in the club's own app can come over without typing anything. An administrator switches it on for one connection. It is off at first.

1. Each time the app is opened, it sends the name and the token of that sign-in to `/v1/oauth/token`, with a proof of the phone's key. The client does this with `signIn.comeOver`.
2. Harbor shows them once to the members' address of that system and gets the entry code of whoever is signed in there. An administrator enters that address, and Harbor takes only a host that belongs to the connected system.
3. Harbor asks the same system over the club's own connection whose code that is.
4. Both answers, the name and one imported record have to agree. Then the phone is signed in to Harbor.

- The token is never stored or logged, and it is sent to no other address. Where another function calls out, the name and the token wait for it sealed. The entry code is not kept, shown or used at a door.
- **It is good for entry and the member's own bookings.** Every other route answers `sign_in_needed`, also for a child of the member. Signing in with a code by email opens the rest.
- **It lasts 7 days,** and the app gets another 7 by showing the token again, a day later at the earliest. From the switch it lasts 30 days, and then the member signs in by email.
- **One phone for each member.** While it is signed in, a second phone goes by email. That email says since when another phone has been signed in, and using the code signs that one out. An email that is newer than the phone's sign-in, or that changed in the last 30 days, does not count. The front desk checks it first. It sees the phone on the member's page and can sign it out. A sign-in that ran out stands in nobody's way.
- **Nobody is found by email here.** A child, somebody who is blocked, a closed record, no imported record or several, two answers that differ, and an answer that is late or unclear: each gets the same `sign_in_needed`, and staff read the reason in the activity.
- **Doors come first.** Coming over has three places of its own among the calls to that system, and takes none from a door. After 10 sign-ins in a row that the system did not know, the address they came from waits for up to 15 minutes. After 100 in a row from several addresses, within 15 minutes, nobody comes over for 15 minutes. Members sign in by email meanwhile. An administrator sees both in the activity, and the second in `paused_until`. An answer that is missing or unclear counts for neither.
- Switching it off signs out every phone that came over. When it is switched on again, members come over anew, and the system is asked both questions again.
- **Signing out.** Whoever signed out in the app can come over again with the same phone and the same app, and the system is asked both questions again. Whoever was signed out by the front desk, or signed in by email since, signs in by email.

Several members can share one phone, so the app tells Harbor about a change of its own user:

```ts
// Each time the app is opened, and after somebody signs in to it.
const theirs = { name, token };
if (!(await harbor.signIn.comeOver(theirs))) await harbor.signIn.start();

// When the app's own user signs out.
await harbor.signIn.signOut();
```

`comeOver` with another name than before signs out whoever was signed in, and only then asks. When Harbor refuses the new one, nobody is signed in. `start` remembers whom `comeOver` was last asked about, so the client knows a member who signed in by email again. With those tokens it keeps a hash of the name and the connection, and not the name. `signOut` forgets both, and it also stops a `comeOver` that is still on its way.

### Who is an adult

`people.is_adult` in the database decides, for signing in, for keeping a sign-in, for joining and for acting for a child. No route has a rule of its own.

- With a birth date, the date decides: 18 years old today. The day begins at midnight at the home club. Without a home club it has to have begun at every club.
- Without one, what staff said decides. They say it on the member's page, with how they know, and it is kept in the audit log. The export and the import format carry it as `adult_said`.
- Without either, somebody is an adult unless anything on record says child: a guardian or caregiver, now or before, the place of a child in a household, or a category such as "junior". Records from another system often have no birth dates, and a child there often has a parent's email. Somebody turned away by mistake can sign in once staff add their birth date or say they are an adult.

Signing a document asks for more and has a check of its own: a birth date, or the word of staff.

## Acting for a child

A member acts for themselves, and for a person when **all** of these are true today:

1. the member is an adult;
2. the other person is not;
3. a relationship from the member to that person is in force, and holds the right that is needed: `view`, `book_for`, `sign_for` or `pay_for`.

Living in the same household is not enough, and no right reaches an adult, a partner included. Anybody else is answered with "not found", which is also the answer for an id that does not exist. The rule is one function, `may` in `developer/me.rs`, and every route goes through it.

What a member sees of a membership depends on who pays. The payer sees the price, the bills and the next payment, which is the first day it is for. A card can be charged on another day. Somebody who is only covered sees the plan and its dates.

## What is never sent

Notes by staff, health notes, categories, blocks and their reasons, old ids, other people's contact details, how many people a plan has, who else is in a class. The routes for members and the public have their own answer types that do not have these fields, and a test loads a person with all of them and searches every answer.

## Limits

| Who | Most requests |
| --- | --- |
| One publishable key from one address | 120 a minute |
| One publishable key in all | 6,000 a minute |
| One member | 120 a minute |
| Signing in, from one address | 60 a minute, and 30 new codes an hour |

Every answer says where the caller stands with `RateLimit` and `RateLimit-Policy`. One over the limit gets `429` with `Retry-After`. Counts are kept in the database, since there may be many copies of the API function. The caller's network address is kept only as a hash and is cleared within a day. With IPv6, a whole `/64` network counts as one address, since a home or a building gets all of it.

## Shape of the API

The [rules for every route](04-api-and-events.md) hold here too: problem details for errors, `Idempotency-Key` on changes, `If-Match` on records with a version, `limit` and `after` with `next` for lists. The two token routes also carry the `error` field that OAuth libraries look for.

### Versions and changes

- Within `/v1` fields, routes and events are only added. Clients must ignore a field they do not know.
- Something that will go away is marked `deprecated` in the API description and answers with `Deprecation` and `Sunset` headers, at least twelve months before it stops.
- What cannot be done by adding arrives as `/v2`, and `/v1` stays for at least twelve months after.
- The client and the elements follow semantic versions. A new Harbor works with every client of the same major version.

## Where the parts come from

The routes here hold the rules about who may do what. What a class, a price or a bill is belongs to other modules. The join is one trait, `Parts` in `developer/parts.rs`. `Mine` in `developer/mine.rs` answers it, for the demo and for an install alike:

| Function | Answered by |
| --- | --- |
| `plans`, `quote`, `join` | catalog and memberships |
| `timetable`, `bookings`, `book`, `cancel_booking` | schedule |
| `options`, `preview_change`, `change` | memberships |
| `papers`, `sign_link` | documents |
| `receipts`, `payment_page` | billing |

Sending the code by email is one function, `send_code` in `developer/mail.rs`. A server on your own machine writes the message into its folder of files.

A route whose module is not there returns `501` with the type `not_ready`. For trying the elements, `harbor serve --sample-parts` answers with invented classes, prices and bills.

## The packages

| Package | What it is |
| --- | --- |
| `@harborforclubs/client` | The API in TypeScript, for browsers and servers: types from the API description, sign-in with PKCE, safe retries, typed errors, webhook signatures |
| `@harborforclubs/react` | Elements for a club's site, and the hooks they are made of |
| `harbor.js` | The same elements as custom elements, for a site without React. Served by Harbor itself |

They are built from the repository, as the guide says, and are not on npm.

The elements never touch card data. Paying and storing a card happen on the payment provider's own page, whose address comes from billing.
