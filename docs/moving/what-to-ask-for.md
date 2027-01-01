---
description: Every kind of data to ask your current provider and your payment provider for, and a letter you can send today.
order: 20
also: export list letter request report names token cards data provider
---

# What to ask for

Every kind of data to ask your current provider and your payment provider for, with [a letter](#letter-to-your-provider) you can send today. Your move in Harbor has the same list under **Data request**, and marks what has arrived.

Before you ask, look in your current system. Most systems let an administrator export lists, on a page called Reports, Export or Data.

## Data Harbor loads

| What | Usually called | Needed |
| --- | --- | --- |
| [Everyone you have a record of](#everyone-you-have-a-record-of) | Member list, customer export, contact report | Yes |
| [Emails, phones and addresses](#emails-phones-and-addresses) | Contact details, mailing list, member list | Yes |
| [Families, and who looks after whom](#families-and-who-looks-after-whom) | Household report, family accounts, linked members | If you have it |
| [Memberships and contracts](#memberships-and-contracts) | Agreement report, active memberships, contract export, subscriptions | Yes |
| [Who shares a bill](#who-shares-a-bill) | Split billing, sponsored memberships, company accounts | If you have it |
| [Freezes, with their dates](#freezes-with-their-dates) | Hold report, freezes, suspended members | If you have it |
| [Plans and prices](#plans-and-prices) | Product list, membership types, price list | If you have it |
| [What each member owes or has in credit](#what-each-member-owes-or-has-in-credit) | Aged receivables, account balances, debtors list | Yes |
| [Payment references](#payment-references) | Token export, stored payment methods, vault migration | Yes |
| [What was billed in the last two months](#what-was-billed-in-the-last-two-months) | Billing run, recurring charges, dues report | Yes |
| [Entry cards and barcodes](#entry-cards-and-barcodes) | Key tags, access cards, barcode list | If you have it |
| [Notes staff wrote](#notes-staff-wrote) | Member notes, comments, contact log | If you have it |
| [The class schedule, and bookings already made](#the-class-schedule-and-bookings-already-made) | Reservations, rosters, class schedule | If you have it |

## Data to keep outside Harbor

Harbor does not load these. Ask your current provider for them all the same, because you may not get them once your contract has ended.

| What | Usually called |
| --- | --- |
| [Signed contracts and waivers](#signed-contracts-and-waivers) | Document export, signed waivers, contract archive |
| [Visits](#visits) | Check in history, attendance |
| [Packs and lessons left](#packs-and-lessons-left) | Session packs, credits, unused visits |
| [Gift cards](#gift-cards) | Gift card balances, stored value |

## What each export should hold

### Everyone you have a record of

Member number, first and last name, birth date, home club, status and joining date. Include children, people who left and people who only pay.

**Why:** Everything else points at a person by member number. A parent who only pays is often missing from a list of members.

### Emails, phones and addresses

Member number with every email, phone and address, and which one is used first.

**Why:** It is how members sign in and hear from you. It is often in the same file as the people.

### Families, and who looks after whom

A family number for each member, the role of each person in the family, and the member number of a child's parent or guardian.

**Why:** Without it a child has nobody who may book, pay or sign.

### Memberships and contracts

Member number, plan, club, status, start and end dates, end of the commitment, the notice this member agreed to, the price this member really pays, how often it is billed, who pays, and the last day already billed, or the word never when nobody was billed for it yet.

**Why:** The price each member pays often differs from the price list. The last day already billed tells Harbor where to begin. Without it a person has to look up each membership before Harbor may charge. The notice can differ between two members on one plan, because somebody who joined years ago signed other terms.

Every membership that costs money needs that day. When nobody was ever billed for one, ask for the word `never` there. Harbor [refuses](matching.md#the-last-day-already-billed) an empty one.

### Who shares a bill

Membership number, the member number or the company of everybody who pays a part, the amount or the percent each pays, and from when to when. If no bill is shared, please say so in writing.

**Why:** Every payer gets a bill for their own part. When this is missing, the whole price goes to one of them. Before a club can switch, a file has to say it, or somebody has to write that nobody shares a bill.

### Freezes, with their dates

Member number, first day, last day and reason, for current and coming freezes.

**Why:** A freeze with no end date is the most common cause of a wrong first bill.

### Plans and prices

Name, price, how often it is billed, the commitment, the notice, and how many people it covers.

**Why:** Harbor can make plans from the names on the memberships. With this list they are complete.

### What each member owes or has in credit

Payer's member number, club, amount and the day it was true, with zero balances left in.

**Why:** Debts and credits move with the member. Ask whether a plus means owed or in credit, because reports differ.

### Payment references

For each payer: member number, the provider's reference for the stored card or bank account, the provider's reference for the payer, the kind, the last four digits, and the expiry month. Never the full number.

**Why:** With the references nobody types a card again. Who holds them, and whether they may move, is a matter between payment providers, and it can take weeks.

Ask your payment provider for this, and not only the club system. If you stay with the provider, ask for a list of the references in your account. If you change it, ask both how one passes the cards to the other. Some cards and many bank debits cannot move, and those members give you a new one.

### What was billed in the last two months

One line for each payer: member number, amount, and whether tax is in it.

**Why:** Harbor works out the same months and compares. This is how you know the first real bills will be right.

### Entry cards and barcodes

Member number and card number.

**Why:** Members keep the card they have.

### Notes staff wrote

Member number, date, author and text.

**Why:** What the desk knows about people is usually nowhere else.

### The class schedule, and bookings already made

Kinds of class, weekly times, every class ahead with its room and coach, who is booked, who waits, and since when. Add courses, camps, lessons and appointments if you have them.

**Why:** Members booked these and expect them to stand.

### Signed contracts and waivers

The signed files, named by member number, with a list of member number, document, version, signer and date.

**Why:** You may have to show one years from now, when the old system is long gone.

### Visits

Member number, club, date and time.

**Why:** Useful for reports, and for finding members who stopped coming.

### Packs and lessons left

Member number, what was bought, how many are left, and when they expire.

**Why:** Members paid for these. A lost lesson is remembered longer than a wrong bill.

### Gift cards

The code, what is left on it, and when it expires.

**Why:** It is money you owe to whoever holds the card.

## Letter to your provider

Copy it, or take the one Harbor writes, which leaves out what you have already.

```text
Subject: Export of our data

Hello,

We are preparing to move (your club) to another system. Please send us a complete export of our data, and tell us by when we can have it.

We need:

1. Everyone you have a record of. Member number, first and last name, birth date, home club, status and joining date. Include children, people who left and people who only pay.
2. Emails, phones and addresses. Member number with every email, phone and address, and which one is used first.
3. Families, and who looks after whom. A family number for each member, the role of each person in the family, and the member number of a child's parent or guardian.
4. Memberships and contracts. Member number, plan, club, status, start and end dates, end of the commitment, the notice this member agreed to, the price this member really pays, how often it is billed, who pays, and the last day already billed, or the word never when nobody was billed for it yet.
5. Who shares a bill. Membership number, the member number or the company of everybody who pays a part, the amount or the percent each pays, and from when to when. If no bill is shared, please say so in writing.
6. Freezes, with their dates. Member number, first day, last day and reason, for current and coming freezes.
7. Plans and prices. Name, price, how often it is billed, the commitment, the notice, and how many people it covers.
8. What each member owes or has in credit. Payer's member number, club, amount and the day it was true, with zero balances left in.
9. What was billed in the last two months. One line for each payer: member number, amount, and whether tax is in it.
10. Entry cards and barcodes. Member number and card number.
11. Notes staff wrote. Member number, date, author and text.
12. The class schedule, and bookings already made. Kinds of class, weekly times, every class ahead with its room and coach, who is booked, who waits, and since when. Add courses, camps, lessons and appointments if you have them.
13. Signed contracts and waivers. The signed files, named by member number, with a list of member number, document, version, signer and date.
14. Visits. Member number, club, date and time.
15. Packs and lessons left. Member number, what was bought, how many are left, and when they expire.
16. Gift cards. The code, what is left on it, and when it expires.

Please send spreadsheets, Excel or CSV, and not PDF. Each row should carry the member number, and the numbers should be the same in every export. Please leave out passwords and full card or bank account numbers.

We will ask for the same export again, once a day if your system can schedule it, and one last time on the day we move. Please tell us how to run it ourselves.

Our members' stored payment methods should move from payment provider to payment provider, and never through us. Please tell us which payment provider holds them, whose account they are in, and whom to contact to have them moved.

Please also confirm how long we can still sign in to look things up after our contract ends.

Thank you,
(your name)
```

## The best answer: let us read it

Many providers keep a second copy of your data for reports, and can let you read it. Then nobody makes files, and Harbor stays current by itself. Ask for this first, and send the letter above as well, because an answer to one can come sooner than to the other.

Ask for five things:

1. **A user who may only read**, made for this and used for nothing else.
2. **Where it is**: the address, the port, the name of the database, and which kind of database it is.
3. **To be let in.** Tell them the address you connect from. Most databases answer only to addresses on a list.
4. **A list of the tables and what is in them**, with the time zone each date and time is kept in, and whether amounts are in cents.
5. **How often it is refreshed**, and which table says when that last happened.

```text
Subject: Reading our data

Hello,

We would like to read our own data directly, from the copy you keep for reports. Please set up a user who can only read, and tell us:

- the address, the port, the name and the kind of the database
- which tables hold members, contact details, families, memberships, who shares a bill, prices, freezes, balances, payment references and classes
- the time zone of each date and time, and whether amounts are in whole cents
- how often the data is refreshed, and where we can see when that last happened
- whether rows that are deleted disappear, or stay and are marked

We need an encrypted connection. If the certificate is your own, please send us the file with your certificate authority. We will connect from this address: (your address).

Thank you,
(your name)
```

Then follow [Connect your current system](connect.md).

## What cannot be moved

- **Passwords.** No system can read them back, and it should not try. Members get a link by email the first time and choose a new one.
- **Full card and bank account numbers.** Harbor refuses them. Your payment provider's references move in their place.
- **The security code on a card.** Nobody may store it, so nobody has it.
- **Approvals given to your current provider by name.** Some bank debit agreements name who collects. Ask your bank whether yours carry over.
- **Reports and screens.** Their figures move. The reports themselves do not, so save the ones finance needs as files.

## If your provider withholds data

[Get data your provider withholds](when-they-refuse.md) says what to do about a PDF, a refusal or a bill for each export.
