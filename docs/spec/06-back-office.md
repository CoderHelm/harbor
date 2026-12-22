# 6. The back office

Staff use this all day, often with someone standing in front of them. It should feel calm, fast and exact.

## What it must feel like

- **Answer first.** A member's page says in the first line whether everything is in order, and if not, what needs doing.
- **Keyboard first.** `Ctrl K` or `Cmd K` finds a member or a page from anywhere. Every action can be reached without a mouse.
- **Fast.** A page shows its frame at once and its content without a jump in layout.
- **Honest.** Empty, loading, failed and partial states are designed. A number that is not known is never shown as zero.
- **Quiet.** Color means something: one accent for what you can act on, and a small set for state. State is never shown by color alone.

## Design system

- **Name and mark.** Harbor, with a mark of two breakwaters around a light.
- **Type.** One family with one ramp of sizes, and tabular figures for money, dates and counts.
- **Color.** Tokens only, defined once for light and once for dark. Text meets WCAG AA contrast in both.
- **Space.** Steps of four pixels.
- **Motion.** Under 200 milliseconds, only to show where something came from, and off when the reader asks for less motion.
- **Words.** Plain sentences in sentence case. A button says what happens. An error says what to do next.

A club can set its name and accent color in settings. Contrast is checked when it does.

## Screens

| Screen | Purpose | |
| --- | --- | --- |
| Sign in | A link that works once, then the staff directory | built, directory sign-in next |
| Overview | How the clubs stand today and what needs attention | built |
| Members | Find anyone by name, email, phone or old id | built |
| Member | One page for the person: standing, household, memberships, balance, contacts, notes, history | built |
| Plans | What is sold and how many hold it | built |
| Move data | Bring files, check, preview, load, reconcile, take data out | built |
| Activity | The audit log in words | built |
| Front desk | Scan, see, let in or turn away, sell, count the drawer | built |
| Stock | What is sold, counts, deliveries and what is running low | built |
| Access | Entry rules, desks, doors, machines and the entry log | built |
| Documents | Who still has to sign, templates and what must be signed | built |
| Signing | What a member or a parent signs, on their own phone or at the desk | built |
| Messages | What was sent, which event sends what, and quiet hours | built |
| Webhooks | Addresses, their deliveries and each try | built |
| Schedule | Build and publish timetables, cover, rosters | |
| Billing | Runs, failures, unpaid balances, matching | |
| Settings | Clubs, staff, roles, keys | |

## The bar for a screen

A screen is finished when all of these hold.

1. It works at 1440, 1024 and 390 pixels wide, in light and dark.
2. It looks right with nothing in it, with three records and with a hundred thousand.
3. It can be used with only a keyboard, with visible focus, and reads sensibly in a screen reader.
4. Loading, empty and error states exist and have been looked at.
5. An automated browser test covers its main task and an accessibility check passes.
