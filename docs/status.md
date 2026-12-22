# What works today

This is the one page that says how far along Harbor is. Everything else links here.

<!-- short -->
**Harbor is being built and is not ready to run a club yet.** Moving a club in and out, people, families, plans, memberships, balances and the schedule work today. Billing runs, the front desk and doors do not exist yet, and members cannot book for themselves.
<!-- /short -->

## The install on AWS

<!-- install -->
**The install has finished in a real AWS account, in about ten minutes.** Signing in there, removing it and coming back from the kept database are still being checked. There is no release yet, so the install commands in these pages have nothing to fetch until the first one is out. Until then, [try Harbor on your own machine](try-it.md).
<!-- /install -->

When you do install it, use an account that holds nothing you need, and [tell us what happened](https://github.com/CoderHelm/harbor/issues).

## Works

- **Moving in.** Send the spreadsheets your old system exports, match their columns on screen, check every row, load, and see that every row and every amount is accounted for.
- **Moving out.** One button or one command writes everything back as plain files.
- **People and families.** One record for each person, with households, who may do what for whom, contacts, notes and the keys they had in the old system.
- **Plans, memberships and balances**, as they were brought in, with who pays and who is covered.
- **The schedule**, for staff: classes and the weekly plan, coaches and cover, rooms and closures, lessons, camps and leagues, bookings, waitlists and check in. A fee or a program is noted and not charged.
- **The back office** for all of that: today, schedule, members, plans, moving data, activity and updates. Light, dark and on a phone.
- **The API** behind it, with keys and permissions, an audit log, and events on AWS.
- **Installing, updating and removing** as one CloudFormation stack.

## Being built, or still to come

- Your own directory for staff sign-in, such as Microsoft, Okta, Google or any OpenID Connect provider, and roles by club. Today every member of staff who can sign in can do everything.
- Webhooks, and API keys made on screen.
- Joining, freezing, cancelling and changing a plan in Harbor.
- Publishing what you sell and show: draft, preview, a second person approves, publish on a date, go back.
- Invoices, monthly billing runs, payments and refunds.
- Booking by members themselves, and messages about a booking.
- Bringing classes and bookings over from an old system.
- The front desk, door codes and cards.
- Contracts, waivers, signatures and messages.
- A login for members.

The [roadmap](spec/08-roadmap.md) has the order, and what has to be true before each part counts as done.
