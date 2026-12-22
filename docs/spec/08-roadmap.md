# 8. Roadmap

Harbor is young. It is **not ready to run a club yet**. This page is the order of the work.

Work is ordered so that data can arrive first. Everything after that can then be tried with a club's own members.

| Milestone | What it brings | Done when |
| --- | --- | --- |
| **1. Data in, data out** | People, households, relationships, plans, memberships, balances. Import, preview, reconcile, export. The first back office screens. Installing, updating and removing on AWS | An export loads into an empty install and comes back the same. Someone who has never seen Harbor can move a sample club using the screens alone |
| **2. Staff and clubs** | Your own directory, roles by club, settings, API keys in the screens, webhooks | Two staff members with different roles see and can do different things, proven by tests on every route |
| **3. Membership changes** | Join, freeze, cancel, change plan, transfer, versioned catalog with prices and policies | Every change can be scheduled, seen before it applies, and undone before its date |
| **4. Billing** | Invoices, monthly runs, a payment adapter, refunds, retries, follow up, and the comparison run for a move | A stopped run carries on and charges nobody twice, proven by killing it at every step |
| **5. Bookings** | Timetables, classes, appointments, courses, camps, waitlists, instructors | A thousand simultaneous requests for one last place sell it once |
| **6. Front desk and access** | Check in, desk sales, codes and cards, the desk service with its allow list | Doors keep working with the network cable pulled out |
| **7. Documents and messages** | Templates, signatures, forms, message adapters | A guardian signs a waiver on a phone with no staff help |
| **8. First stable release** | Upgrade path, signed releases, load tests, an outside security review | A club has run a full billing month on it |

Milestone 3 is part built: memberships can be sold, frozen, cancelled, bought out, moved to another plan, club or person, repriced and shared with a company, and each change is shown first and can be undone before its day. Versioned products and published prices are not part of it yet. What a membership owes is charged by a billing run, see [Billing](10-billing.md).

Milestone 4 is built and has only been tried with a pretend payment provider. The Stripe adapter follows Stripe's documentation and has never been used with a real account, and no club has billed with it.

The guided move, from following an old system to switching a club and going back, is built with its screens and [its guide](../moving/README.md). No club has moved with it yet. Another system's database can be read with [one command](../moving/connect.md), which runs on the club's own computer. It is new and not proven yet. Reading it from inside the AWS install is not built. Signed documents, entries, packs, gift cards, programs and appointments cannot be brought over yet.

Milestone 1 is built and is being proven. It can be tried on your own machine. Of milestone 5 the server and the staff screens are written. Members cannot book for themselves yet, no message is sent about a booking, and a program is noted but not charged. Fees for late cancels and no shows are on the next bill. [What works today](../status.md) says what has been proven on AWS. Milestones ship when their "done when" is true, so there are no dates here.

A public demo with a copy for each visitor is built and tested on one machine, and has not run on AWS yet. Hosting many clubs in one install is [a plan](09-hosted-clubs.md) and not a milestone.

Parts of 6 and 7 are built: check in, desk sales, codes and cards, the desk service, signing, letters, email and webhooks. The desk service is proven with a scanner and a door made of software, and no real door relay has an adapter yet. Messages ship with their texts in English only, and the kinds about payments wait for billing. Nothing has sent email through Amazon SES in a real account, or read what comes back from it.

## How to help

The most useful thing today is trying the import with the shape of data your system exports. Open an issue with the column names and what did not fit. **Never attach real member data.**
