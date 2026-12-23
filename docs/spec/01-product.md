# 1. Product

## The problem

A club's member system holds everything at once: who people are, what they bought, what they owe, what they booked and whether the door opens. Those systems tend to share the same faults.

- A person is tied to one location or one email address, so families, transfers and shared inboxes break them.
- The member, the payer and the login are one record, so a parent cannot simply pay and book for a child.
- Rules live in code or in product names, so a price change needs a developer.
- Data is hard to get in and harder to get out.

Harbor is built around the opposite choices.

## Who it is for

- **A single club** that wants to run its own system on one small server.
- **A group of clubs** with several locations, companies, time zones and currencies.
- **Developers** who build a website, an app or a report on top of a club's data.

One install serves one organization. It can hold many clubs and many legal entities.

## What it covers

| Area | What it holds |
| --- | --- |
| People | Profiles, contacts, households, relationships and the rights that come with them, company accounts, notes, consents |
| Catalog | Plans, packs, services, fees, prices, offers, policies, document templates |
| Content | One place to write, preview, approve, publish and bring back everything in the catalog, together with club details, pages, news and images |
| Memberships | Who is covered, who pays, price lines with reasons, freezes, changes with an effective date |
| Billing | Accounts, stored payment methods, invoices, payments, refunds, a ledger, monthly runs, follow up on unpaid balances |
| Bookings | Timetables, classes, appointments, courts, courses, camps, teams, instructors, waitlists |
| Access | Codes and cards, doors, entries, an allow list for when the link is down |
| Documents | Contracts, waivers, signatures, forms |
| Platform | Clubs, staff, sign-in, roles by club, API keys, audit log, events, webhooks, imports and exports |

## Rules every feature follows

1. **A person has one id for life.** It is never tied to a club, an email address or another system's key.
2. **The payer, the person covered and the login are separate records.** A child needs no login. A parent pays for a plan they do not use. A company pays for its employees.
3. **Rights are explicit.** Booking, paying, signing and viewing for someone else come from a relationship between two people, checked on the server. Sharing a household grants nothing.
4. **Money is only added to.** Ledger lines are never edited. A correction is a new line that points at the old one. Balances are worked out from the lines.
5. **Charging twice must be impossible.** Every change and every charge carries a key, and a repeat returns the first answer.
6. **Changes have a date and a reason.** Freezes, cancellations, price changes and transfers are scheduled records. History is not overwritten.
7. **Rules are records.** A price, a policy or a required document is edited by staff, approved by a second person and published as a version that is never edited. What a member bought keeps the terms it was sold under.
8. **Every change leaves an event and an audit entry,** saved in the same transaction as the change.
9. **Everything has an API.** The back office uses the public API and nothing else. A key reads, books and records for a program. What a member or a colleague has to answer for, such as selling a membership or charging a card, takes a person who signed in.
10. **Your data leaves as easily as it arrived.** Export writes the same format that import reads.

## Run it yourself, or have it hosted

Harbor is free to run in your own AWS account, with everything in it, and it stays that way. The same program can also [hold many teams on one server](09-hosted-clubs.md), for organizations that want Harbor without an account of their own. Nothing is kept back from the one you run yourself.

## Not in scope

- Food and drink point of sale, payroll and general accounting. Harbor hands those systems what they need.
- A website builder. Harbor holds the words, images and prices for your website and apps, and gives them out through its API. How they look there is up to the website.
