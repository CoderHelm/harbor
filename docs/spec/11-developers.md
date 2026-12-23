# 11. Building on Harbor

A club can put Harbor inside its own website or app, or let somebody else build one. This page says who may call the API, how each of them proves who they are, and what each can never reach. How to use it is in the [developer guide](../developers/README.md).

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

```mermaid
sequenceDiagram
  participant app as Website or app
  participant harbor as Harbor's own page
  participant worker as Worker
  participant mail as The member's email
  app->>harbor: /v1/oauth/authorize, with the S256 challenge
  harbor->>worker: "somebody typed this address"
  worker->>mail: a code, if there is a reason to
  mail-->>harbor: the member types the code
  harbor-->>app: back to the exact address, with a code that works once
  app->>harbor: /v1/oauth/token, with the verifier
  harbor-->>app: access token (10 minutes), refresh token
```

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

What a member sees of a membership depends on who pays. The payer sees the price and the bills. Somebody who is only covered sees the plan and its dates.

## What is never sent

Notes by staff, health notes, categories, blocks and their reasons, old ids, other people's contact details, how many people a plan has, who else is in a class. The routes for members and the public have their own answer types that do not have these fields, and a test loads a person with all of them and searches every answer.

## Limits

| Who | Most requests |
| --- | --- |
| One publishable key from one address | 120 a minute |
| One publishable key in all | 6,000 a minute |
| One member | 120 a minute |
| Signing in, from one address | 60 a minute, and 30 new codes an hour |

Every answer says where the caller stands with `RateLimit` and `RateLimit-Policy`. One over the limit gets `429` with `Retry-After`. Counts are kept in the database, since there may be many copies of the API function. The caller's network address is kept only as a hash and is cleared within a day.

On a [server with many teams](09-hosted-clubs.md) each team has its own keys, sites and counts, and they work only at that team's address. Members cannot sign in there yet. A team that is put back from a copy keeps the keys it has now, and its members sign in again.

## Shape of the API

The [rules for every route](04-api-and-events.md) hold here too: problem details for errors, `Idempotency-Key` on changes, `If-Match` on records with a version, `limit` and `after` with `next` for lists. The two token routes also carry the `error` field that OAuth libraries look for.

### Versions and changes

- Within `/v1` fields, routes and events are only added. Clients must ignore a field they do not know.
- Something that will go away is marked `deprecated` in the API description and answers with `Deprecation` and `Sunset` headers, at least twelve months before it stops.
- What cannot be done by adding arrives as `/v2`, and `/v1` stays for at least twelve months after.
- The client and the elements follow semantic versions. A new Harbor works with every client of the same major version.

## Where the parts come from

The routes here hold the rules about who may do what. What a class, a price or a bill is belongs to other modules. The join is one trait, `Parts` in `developer/parts.rs`:

| Function | Answered by |
| --- | --- |
| `plans` | the published plans, in `developer/shelf.rs`. `version_id` says which version somebody saw |
| `quote`, `join` | memberships and billing |
| `timetable`, `bookings`, `book`, `cancel_booking` | schedule |
| `options`, `preview_change`, `change` | memberships |
| `papers`, `sign_link` | documents |
| `receipts`, `payment_page` | billing |

Sending the code by email is one function, `send_code` in `developer/mail.rs`, which messages will answer. Until then a server on your own machine writes the message into its folder of files.

### Joining and paying

`Billed` in `developer/billed.rs` answers `quote`, `join`, `receipts` and `payment_page` with the club's own memberships and bills.

- A membership that somebody buys online begins when its first payment has arrived. Until then it is a row in `members.waiting_membership` and no membership. So there is no entry, no booking, no bill, no debt and no count of members to keep it out of. Staff see it on the member's page as "Waiting for the first payment", and `/v1/me/memberships` gives it the state `waiting`.
- The membership, its first bill and the payment are written in one transaction, when the provider's word arrives. Whatever is cut off, there is never one without the others.
- What the member saw and agreed to is what happens. The first day, the price, the commitment, the notice, the people it covers, the tax and the sum of the first bill are kept with the purchase and hold when the payment arrives, whatever the club has changed since and also when the plan is not sold any more. That is so while the page is open, which is an hour, and for a day after it. A payment that is on its way holds the purchase for as long as it takes, see below. A month that ends in between is billed by its run like for everybody else. When that run was over before the payment arrived, its check names the membership as not billed, the list of runs counts one more to look at, and the next run bills the month once. `next_payment` in `/v1/me/memberships` tells the member the whole sum of the next bill, with a row for each month in it. It is worked out by the functions of the run, for the month of the next run.
- A first day in a later month is paid for when joining, and the page says for which days. The membership begins on that day if the payment has arrived by then. If nobody has paid by then, the purchase ends like any other that was not paid, and money that comes after the day is credit for a person to look at. The run of that month finds the days billed.
- A payment from a bank account can take days. Once the provider says that the payer is done, the purchase stays open until the payment has arrived or was refused, however long that is. A first day that is still ahead is kept. One that has passed becomes the day the money came, and the first bill is for the days from then on, at the price that was agreed to. The end of the commitment does not move. What is left of the payment is the member's credit. Over the end of a month the bill can come to more than the payment, and the rest is owed like any other bill. The words say all this before the button. A card that was paid with in time and is only heard of later is treated the same.
- When the bank refuses such a payment, nothing begins and nothing is owed. The page to pay says why in plain words, and so does `/v1/me/memberships` for 30 days or until they buy again: `payment` is `refused` and `refused` has the reason. Money the bank takes back after it had arrived is an ordinary debt of a member.
- Joining again while the payment is on its way leads back to the page, which says so. Another plan is refused with the name of the first. There is never a second payment.
- What costs nothing begins at once: a free start, or credit that covers it. So does every sale by staff.
- When the page to pay has ended without a payment, the purchase is taken back and nobody owes anything. The rules for that are the ones for [every page to pay](10-billing.md#a-link-to-pay): silence never ends it, and neither does a payment on its way. A link that nobody opened ends after a day.
- Money that arrives later than that is recorded as credit and listed for a person the same day. The same happens when the membership can no longer begin, because the person was blocked or bought the plan at the desk meanwhile.
- Joining the same plan again leads back to the page they have. Another plan takes its place while no page was opened. When one is open, joining answers `still_paying`, and the member goes on with the first plan or gives it up. Giving up closes the page the way staff close one, never while a payment is on its way, and ends when the provider has said for certain that nobody paid.
- What the page asks for may count on credit, or on what was paid ahead. That part is posted to `set_aside` when the purchase is written down, so no other bill, run or refund uses it. It goes back to where it came from when the purchase ends, and into the first bill when it begins, each in the same transaction.
- Giving up answers with `choose_at`: when something else can be chosen, if no payment is heard of until then. It is half an hour after the provider first said that the page is closed, and the few minutes until Harbor looks again. `/v1/me/memberships` and the page to pay say the same. The elements ask again by themselves at that time.
- One account has one purchase that waits. Two records of one person are not made one while the page to pay of either is open or a payment is on its way. When both wait and no page was opened, the purchase of the record that goes is taken back.
- The first bill is made by the functions of the monthly run and saves the days it is for, so a run never bills them again.
- A quote does the same work and undoes it, so it says exactly what joining costs.
- Harbor keeps no address that opens a page to pay. With the `Idempotency-Key` it keeps the id of the link, and a repeat gets a new link to the same page.
- Joining is refused, and nothing is saved, when Harbor may not charge the payer, when something else is owed or on its way, when somebody has the plan already, and when the club has no provider to pay with.
- Paying goes over the page behind a link, the same as a link that staff send. One payer has one open page at a time, whatever the number of links.
- That page carries the club's name. It shows what was agreed, line by line, and who pays when somebody else bought it, all as it was kept when they joined and never worked out again. Before the button it says what comes after the first bill: from which day, how much, how the club gets it and how to leave. Those words are kept with the purchase. The payer agrees to them by going on, and Harbor keeps when that was, from which address and with which browser. When the lines do not come to the amount, the credit is not set aside any more, somebody has the plan by now or may not buy, it says so and leads to no payment.
- A card the bank refuses is said there, and the same page of the provider takes another one. Once it is paid the page says how much, on which day and, when the provider told it, with which card. A payment that came too late is called that, and the page says whether it is still their credit or was given back.
- That page shows a way back to the address the app gave, which was checked against the app's own addresses when the link was made.
- The card of the first payment is kept and charged for what comes after it, when those words said so. They name the day, the amount and what else the card is charged for. Storing the card and taking the payment are one question to the provider, so there is never a second charge.
- The card is kept only once the payment has arrived and the membership has begun, and only when the payer went on after reading the words with that version. A purchase made under older words keeps none. Neither does a payment that was refused, came too late or was disputed.
- When the payment arrives and the card does not, the membership begins all the same. Nothing is charged by itself, and the elements ask the member for a card. The provider may tell of the card before the payment, long after it, or twice. It comes to the same.
- A payer whose stored card or bank account still works pays the next months with that one, and one who gets invoices goes on getting them. The words say which it is. A club that takes only bank payments keeps nothing here, because a bank account needs the words of a page of its own.
- Every rule for charging a stored card counts for this one from the first minute: one try a day by itself, and nothing while a person has to look at an earlier payment of the payer.
- `GET /v1/memberships/{id}/agreement` tells staff what the member agreed to, in which version and when. The address and the browser are only there for who may read the log.

The plans are the ones published and in effect at the club that day, behind the trait `Shelf`. The purchase keeps the version it was sold from. The price is the one everybody gets. When the desk would ask another price of this person, such as an offer for families, joining online is refused and leads to the club.

Nobody can join online yet. Harbor has no way to send a member the code to sign in with once it runs on AWS, so joining stays closed there for every plan.

Until a module answers, its routes return `501` with the type `not_ready`. For trying the elements, `harbor serve --sample-parts` answers with invented classes, prices and bills. `harbor serve --sample-shop` sells every published plan with a price, with real bills at clubs that only have the pretend provider, to try how joining and paying go.

## The packages

| Package | What it is |
| --- | --- |
| `@harborforclubs/client` | The API in TypeScript, for browsers and servers: types from the API description, sign-in with PKCE, safe retries, typed errors, webhook signatures |
| `@harborforclubs/react` | Elements for a club's site, and the hooks they are made of |
| `harbor.js` | The same elements as custom elements, for a site without React. Served by Harbor itself |

Neither is on npm yet. Until then the guide says how to build them from the repository.

The elements never touch card data. Paying and storing a card happen on the payment provider's own page, which is opened from a page of Harbor's.
