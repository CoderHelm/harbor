# 6. The back office

Staff use this all day, often with someone standing in front of them. It should feel calm, fast and exact.

## What it must feel like

- **Answer first.** A member's page says first what needs doing, if anything does.
- **Keyboard first.** `Ctrl K` or `Cmd K` finds a member or a page from anywhere. Every action can be reached without a mouse.
- **Fast.** A page shows its frame at once and its content without a jump in layout.
- **Honest.** Empty, loading, failed and partial states are designed. A number that is not known is never shown as zero.
- **Quiet.** Plain rows, one accent, and no decoration.

## Design system

- **Frame.** A menu at the left with the areas and their pages, and one thin bar on top with the club somebody works in, the search, what waits for approval, and the account. The settings have a menu of their own, with a search. The menu can be folded, starts folded on a tablet except in the settings, and is behind a button on a phone. It shows only what somebody may open. Every page is one line in `web/src/areas.tsx`; the menu, the search and the addresses all read it.
- **Choosing.** Whatever can be long, such as clubs, coaches and classes, is found by typing. A list to pick from is only for a few things that never grow.
- **Type.** One family, Inter. A page title is 20 pixels, a section title 14, text 14 with a mouse and 15 on a phone, and small text 13. Nothing is smaller, and nothing is bolder than 600. Digits have equal widths, so money, dates and counts line up.
- **Color.** Neutral greys, defined once for light and once for dark in `web/src/styles.css`. Blue is for links and for the button that moves money. Red is for a problem, in words. Green is only the answer at the front desk. There is no other color, and a status is always a word.
- **Rows.** A list is plain rows: a bold first line, a quiet second one, a thin line between. Facts are a label and a value. A box with a border is only for one thing that needs doing now.
- **Space.** A page uses the whole window beside the menu. Space and a black line separate sections, not boxes.
- **Buttons.** One black button on a page, for its main action. A button is blue only where pressing it moves money at once: Take payment, Refund, Run now, Start billing. Every other strong button is black, also in a dialog, such as Plan the increase or Load.
- **Motion.** Almost none, and none when the reader asks for less.
- **Words.** Short and plain, in sentence case. A button says what happens. An error says what to do next.

The shared parts are in `web/src/ui`: page, sections, facts, lists, views, fields, dates, people, dialogs, menus, the panel beside a list, and messages with undo. A new screen is made of these.

## Screens

| Screen | Purpose | |
| --- | --- | --- |
| Sign in | The ways that are on, a one time link on your own machine, a lock screen | built |
| Overview | How a day went at every club, who needs attention, and what is owed at each club | built |
| Members | Find anyone by name, email, phone or card number | built |
| Member | One page for the person: memberships and what can be done to them, household, balance, contacts, notes, blocks, history with what is planned | built |
| Member, Payments | What the person owes and why, how they pay, every bill and payment, and taking money at the desk | built |
| Member, Make one of two records | Two records side by side, what is kept of each, and why it is one person | built |
| Members, Sell a membership | Who, which plan, from when, who pays, and the first payment beside it | built |
| Members, Scheduled changes | What is about to happen, by day, with a way to stop it | built |
| Members, Companies | Agreements, and the people a company says it employs | built |
| Products, Price changes | A new price for everybody on a plan, looked at and corrected before it is planned | built |
| Products, Products | Plans, packs, services, fees, shop items and what they allow, with price, members and status | built |
| Products, Prices | Prices | built |
| Products, Discounts | Discounts, codes and other price rules | built |
| Products, Policies | Freezes, cancellations, unpaid balances, bookings | built |
| Approvals | What waits for a second person, releases, and a calendar of what goes out when | built |
| Settings, Club hours | Where each club is, when it is open and how to reach it | built |
| Products, Images | The image library, each image with words for people who cannot see it | built |
| One record | One form for every kind, beside what somebody would see and pay at a club, on a day. What changed, every version, publish now or from a day | built |
| Settings, Move data | Bring files, check, preview, load, reconcile, take data out | built |
| Settings, Activity | The audit log in words | built |
| Settings, Updates | The running version and the next one | built |
| Front desk | Scan, see, check in, sell, count the drawer | built |
| Front desk, Check-ins | Who came in, and who was not checked in | built |
| Front desk, Sales | Receipts, returns and cash drawers | built |
| Front desk, Stock | What is sold, counts, deliveries and what is running low | built |
| Members, Signatures | Who still has to sign, the texts, letters and what must be signed | built |
| Signing | What a member or a parent signs, on their own phone or at the desk | built |
| Settings, Access and doors | Entry rules, desks, doors and machines | built |
| Members, Messages | What was sent and what did not arrive, every kind of message with its text, and how each club writes | built |
| Stop news | What a link under news opens, without signing in | built |
| Settings, Webhooks | Addresses, their deliveries and each try | built |
| Calendar | The day and the week, moving classes, rosters and check in | built |
| Calendar, Edit the usual week | Classes that repeat, made weeks ahead, published after a look at what changes | built |
| Calendar, Programs | Seasons, lessons, camps and leagues with enrollment and waitlists | built. A program has one price or is free, and enrolling makes the bill |
| Calendar, Room bookings | One day in every room, side by side | built |
| Calendar, Coaches | Qualifications, cover, hours and pay | built |
| Calendar, Room bookings, Closures | Closed rooms and requests to rent one | built |
| Settings, Schedule and booking | What is taught, rooms, booking rules, levels | built |
| Overview, My day | A coach's own classes and the cover they could take | built |
| Billing, Billing runs | The preview of a month, why it differs from the month before, who to look at, the run as it goes, and whether anybody was missed | built |
| Billing, Unpaid | Who owes what, what happens to them next, and money that is to be written off | built |
| Billing, Invoices | Every bill and credit note, on a page that prints | built |
| Billing, Payments | Every payment and refund | built |
| Billing, Payouts | What the provider paid out and what was brought to the bank, against the payments in it | built |
| Reports, Memberships | Who joined and left over several weeks, by plan and by club, and how long memberships last | built |
| Reports, Attendance | Who came to the classes, split by class, room, hour, weekday, club or coach | built |
| Reports, Coaches' hours | Hours held and pay, by coach and by club | built |
| Settings, Billing setup | Numbering, tax, accounts, the payment provider, the steps when somebody owes, bills to companies, and the export | built |
| Settings, Tax and account codes | Which income account and tax category a sale belongs to | built |
| Settings, Staff and Roles | Who may come in, what each role can do, and a check of what one person can do and why | built |
| Settings, Sign in | Company directories, two step, how long a sign-in lasts | built |
| Settings, API keys | Keys for other programs | built |
| Your account | Your role, how you sign in, and where you are signed in | built |
| Settings, Clubs | The clubs, and the name and address of each | built |

## Changing a membership

Every change opens the same box: what is asked, then **What changes**, then the reason, then a button that says what it does. What changes is worked out by the server from the same rules that save it, so the two cannot differ. It says the new state and its dates, the price and from when, the next payment, what is lost, planned changes that will no longer happen, and what the terms of the plan say. A change against the terms needs a tick, and the history keeps who ticked it. After it is saved there is an undo, and a change whose day has not come can be undone from the member's page, from the history and from the list of coming changes.

## The bar for a screen

A screen is finished when all of these hold.

1. It works at 1440, 1024 and 390 pixels wide, in light and dark.
2. It looks right with nothing in it, with three records and with a hundred thousand.
3. It can be used with only a keyboard, with visible focus, and reads sensibly in a screen reader.
4. Loading, empty and error states exist and have been looked at.
5. An automated browser test covers its main task and an accessibility check passes.
