---
description: The ten roles Harbor starts with, what each can do, and how to make your own.
order: 20
also: permission rights access administrator manager front desk coach finance
---

# Roles and permissions

A role is a list of things a person can do, at every club or at the ones you name. A person can have several roles.

| Role | What it is for |
| --- | --- |
| Administrator | Runs Harbor: staff, sign-in, keys, updates and everything else |
| Club manager | Runs a club day to day, its staff included, and exports its lists |
| Member services | Handles memberships, from joining to leaving, and each member's bills |
| Front desk | Greets members, checks them in, books them. Sells and freezes memberships. Sees each member's balance, but not the club's totals |
| Schedule manager | Builds the schedule and manages bookings |
| Coach | Sees the classes they teach and who is booked, checks people in, takes cover and says when they are away |
| Finance | Handles invoices, payments, refunds and unpaid balances |
| Content editor | Writes plans, prices, policies and club hours, for someone else to approve |
| Content approver | Approves and publishes what editors write, and sees documents |
| Read only | Sees members, what each one owes, memberships and the schedule, but can't change anything |

All but Administrator can be changed. Open **Settings**, **Roles** to see and change what each can do.

There are three permissions for memberships:

| Permission | What it allows | Included in |
| --- | --- | --- |
| **Memberships**, Sell and freeze | Sell a plan at its price, freeze within the terms, end a freeze | Front desk, Member services, Club manager |
| **Memberships**, Change and end | Every other change, and a price set by hand | Member services, Club manager |
| **Memberships**, Allow exceptions | Make changes the terms don't allow | Club manager |

There are two permissions for seeing money:

| Permission | What it shows | Included in |
| --- | --- | --- |
| **Money**, One member's bills | The **Payments** page of a member, and their invoices | Front desk, Member services, Read only, Finance, Club manager |
| **Money**, The club's billing | Everything under **Billing**, lists of who owes, and totals. It includes the first one | Finance, Club manager |

With the first one alone, a payment shows its amount, day, card ending and a plain reason when it failed. It says whether the member can pay another way now. Only staff who can see the whole club's billing, or who bill and take payments, see the provider and its numbers. Only staff who bill and take payments see what to do next.

**Data**, Reports shows how many people joined, cancelled and attended classes. Each report also needs the permission for what it counts, so Finance sees memberships, Schedule manager sees class attendance, and Club manager sees both. The report on coaches' hours needs no other permission, because pay is based on it. Staff who can change the schedule see it too.

**Data**, Export lists lets staff [export a list to a file](../taking-data-out.md#export-a-list). The file includes only the clubs and details they can see, and they need to have signed in within the last 10 minutes. Club manager includes this permission. To [take a copy of everything](../taking-data-out.md), they also need **Settings**, Sign in, keys, updates, and both permissions at every club.
The money at the desk is split the same way:

| Under **Sales** | Front desk | Club manager, Finance |
| --- | --- | --- |
| Sales and returns | Each one | Each one |
| Payments toward a balance | On the page of the member | Listed under **Payments** as well |
| Cash drawers | Only their own | Everyone's |
| Drawers that did not add up | Their own, among the others | Listed under **Did not add up** |
| What should be in a drawer | After it is counted | After it is counted |

The list of sales has no totals, for any role.

What is sold belongs to **Front desk**, Manage doors, entry and what is sold, which Club manager includes. It allows seeing the desks, doors and items of a club, adding an item, changing it and its price, and removing it. It doesn't show sales, stock history or who came in. The front desk can count stock, enter deliveries and move stock, but can't set prices.

An update never changes what your staff can do without asking you. If a new permission fits a role, or a role can do more than it needs, **Roles** asks you once. Until you answer, the role doesn't change.

## Create a role

1. Open **Settings**, **Roles** and press **Add a role**.
2. Give it a name, and tick what it can do. Each area has its own row. Point at a checkbox to read what it means.
3. Press **Add role**, and give it to people under **Staff**.

![The role Front desk, with a row for each area and a tick for each thing it can do](../images/role-wide-light.webp)

A change to a role takes effect right away for everyone who has it.

A permission to change something comes with the permission to see it. When you tick **Edit** under **Members**, Harbor ticks **See** as well and keeps it ticked, and says what needs it. If a role can change things it can't see, its page says what is missing. Save the role to add it.

## Require the company directory

Open the role and tick **Needs the company directory**. The role then only works for people who sign in with your company's directory. [Signing in](../sign-in.md#for-one-role) explains what others see.

## Compare roles

Press **Compare roles** on **Roles** and choose two to four. Harbor shows the differences first.

## Check a person's permissions

Press **Check a person** on **Roles**. Choose the person and a club, and Harbor shows what they can do there and which role allows it.

## Rules for roles

- Nobody can give permissions they don't have themselves.
- There is always at least one administrator.
- A role for one club only shows that club's members. [Find a member](../using/find-somebody.md#if-a-member-is-not-found) explains who is included.
- Merging records and changing companies need a role for every club, because they affect all clubs.
- To link a coach to their classes, open the coach under **Coaches**, press **Edit details** and enter their email.
