# What works today

This is the one page that says how far along Harbor is. Everything else links here.

<!-- short -->
**Harbor is being built and is not ready to run a club yet.** Moving a club in and out, people, families, memberships with their freezes and plan changes, the schedule, the front desk and signing work today. Billing and payments are built and have only been tried with a pretend payment provider. No real door has been opened with it.
<!-- /short -->

## The install on AWS

<!-- install -->
**The install has finished in a real AWS account, in about ten minutes.** Removing Harbor there and bringing it back from the kept database works too, after which people set their password and authenticator app again. Signing in was changed since, to add company directories, and has not been tried on AWS in its new form. Nor has updating to a newer version. There is no release yet, so the install commands in these pages have nothing to fetch until the first one is out. Until then, [try Harbor on your own machine](try-it.md).
<!-- /install -->

When you do install it, use an account that holds nothing you need, and [tell us what happened](https://github.com/CoderHelm/harbor/issues).

## Works

- **Moving in.** Send the spreadsheets your old system exports, match their columns on screen, check every row, load, and see that every row and every amount is accounted for.
- **The guided move.** Ten steps from the first export to the last bill of your old system: Harbor follows it one way, compares a month of bills, rehearses, takes over a club, some people or some classes, and gives them back. It is tested with invented clubs, and no club has moved with it yet. [The guide](moving/README.md) says on each page what is missing.
- **Classes and bookings from an old system,** when they come in Harbor's own files. Matching the columns of another export on screen is not built.
- **Moving out.** One button or one command writes everything back as plain files.
- **People and families.** One record for each person, with households, who may do what for whom, contacts, notes and the keys they had in the old system.
- **Memberships.** Sell, freeze, end, change the plan, the price or who pays, and raise a price for everyone on a plan. Each change is shown first and can be undone before its day. What a membership owes goes on the next bill.
- **Households and companies.** Who may do what for whom, and companies that pay a part for their people.
- **Balances**, as they were brought in.
- **The schedule**, for staff: classes and the weekly plan, coaches and cover, rooms and closures, lessons, camps and leagues, bookings, waitlists and check in. Fees for late cancels and no shows go on the next bill. A program is noted and not charged.
- **Billing and payments, with a pretend payment provider only.** Invoices and credit notes, the monthly run with its preview, payments, refunds, what is owed and what happens next, gift cards, payouts matched to payments, and the export for finance. The Stripe adapter follows Stripe's documentation. No payment provider has been tried with a real account, and no club has billed with Harbor. Do not charge real people with it yet.
- **The back office** for all of that: today, schedule, members, plans, billing, moving data, activity and updates. Light, dark and on a phone.
- **The front desk.** Who comes in and why somebody may not, by name, card or a code that changes, guests, sales from stock, returns and the cash drawer. Money is noted as taken in cash, by check or on account. No card terminal is connected.
- **Doors**, up to the lock: codes, cards, when a plan opens a door, and a small program beside the door that keeps working without the internet. It is proven with a scanner and a door made of software. No real door relay has an adapter yet.
- **Papers.** Waivers, contracts and forms signed on a phone or at the desk, letters written by themselves, who still has to sign, how long each is kept, and everything about one person in one file.
- **Email** to people, with texts you can change, such as for a booking or a freeze, news that can be stopped with one click, and quiet hours. The texts are in English. No email has been sent from a real AWS account yet.
- **Webhooks** that are signed and tried again.
- **Staff, roles and signing in.** Roles by club, with Microsoft, Okta, Google or any OpenID Connect provider, or a password and a second step. It is tested against a provider made for the tests, and not yet against a real one. [Signing in](sign-in.md) has the details.
- **The back office** for all of that: today, the front desk, schedule, members, plans, documents, messages, access, moving data, activity and updates. Light, dark and on a phone.
- **The API** behind it, with keys made on screen, permissions, an audit log, and events on AWS.
- **Installing and removing** as one CloudFormation stack.

## Being built, or still to come

- Updating on AWS, which is written and has not been tried there.
- People joining by themselves online.
- Publishing what you sell and show: draft, preview, a second person approves, publish on a date, go back.
- Billing proven with a real account at a payment provider, and payments for programs.
- Bringing over packs, gift cards, programs and appointments.
- Cards taken at the desk, and adapters for real doors.
- Text messages to phones, except through a program of your own, and messages about payments.
- A login for members.

The [roadmap](spec/08-roadmap.md) has the order, and what has to be true before each part counts as done.
