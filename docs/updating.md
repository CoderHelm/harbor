---
who: Whoever may change updates, such as Administrator
also: upgrade release version new patch rollback automatic
---

# Update Harbor

One press installs the newest release in your account. If requests start to fail, the update is taken back by itself.

Before you press it for the first time, [make a snapshot of the database](backups.md).

Harbor looks for a release every hour and shows it under **Settings**, **Updates**, where one press starts it. An update prepares a CloudFormation change set, refuses it if it would replace or remove your database, your files or the list of staff, applies it, and watches for ten minutes. If requests start to fail, AWS takes the whole update back. Database changes always work with the release before, so going back is safe.

## Prices that were planned before

If a price change was planned before your club began to send messages about prices, Harbor writes to nobody about it by itself. **Messages** says how many of these messages wait for you, and they go only after somebody presses **Send them**.

## What a club sees after the update that moves payments

- Payments that failed or were disputed before the update are read by the rules that hold now. A card that was reported stolen, an account that was closed and a permission that was taken back are not charged again, and the payer is asked for another way to pay.
- Some payers stand under **Billing**, **Billing runs**, **Needs attention**, until a person has looked: those with an open or lost dispute, with a bank debit that came back, or with a payment that failed for a reason Harbor does not know. Each says why. Whoever has looked allows the charge or asks for another way to pay.
- A card that worked again since then goes on as before. Nothing is charged twice, also not on the day of the update.
- A club whose members or cards were brought over from another system, and that Harbor has never billed, counts as charged by that system. Every billing page says so. Harbor charges nobody there until somebody [confirms the switch](moving/09-switch.md). A club that Harbor bills already changes nothing.

## What changes for roles after the update that parts one member from the whole club

Roles and API keys that could only see members or memberships no longer see balances, lists of who owes, price increases, or the list of every planned change. Changing a company now takes the right to change memberships as well. Roles that could see billing keep all of it, and **Settings**, **Roles** asks once whether some of them, such as Front desk, still need it. Reports have a permission of their own, **See reports about whole clubs**. Roles that could see billing have it. Schedule manager is asked about once, and any other role gets it only from you.

**If a program of yours reads payments,** look at three fields. What a caller gets depends on their permissions at the club of the payment:

- `provider` of a stored way to pay can be `null`. It has a name only with `billing.read` or `billing.write`.
- `look` of a payment has short words for the front desk, unless the caller has `billing.write`. They say what happened and whether the member may pay another way now. This goes for a key with only `billing.read` too, so do not compare these words with fixed text.
- `to_do` of a payment is there only with `billing.write`.

## Automatic updates

Set `AutoUpdate` to `on` and Harbor updates itself in the hour you choose with `UpdateDay`, `UpdateHour` and `UpdateTimezone`. A release that was taken back once is not tried again by itself.

## Update from a terminal

```sh
npx -y github:CoderHelm/harbor update
```

It says how many things will change and waits for a yes. Harbor only moves forward: an older release is refused.

## Update with your own pipeline

If you deploy Harbor with a pipeline of your own, fill in `RolesBoundary` with a policy that limits every role in the stack. Harbor then has no role to update itself with, and leaves it to the pipeline. The one this project uses is in [Deploying from GitHub](running/from-github.md).

## Releases that need more permission

The update role cannot give itself more permission. If a release needs more, its notes say so, and an administrator applies it once by updating the stack in the CloudFormation console with a role of their own.

## Time zones

Countries change their clocks, sometimes with a few weeks' notice. Harbor carries the rules of every time zone with it, so new ones come with an ordinary update, and **Settings**, **Updates** shows which release of them it goes by. The program and the database use the same ones, whatever your database server knows. If an update is taken back, the newer rules stay.

Until an install is updated, both go on with the rules they have. If your country announces a change, install the newest release before the day it takes effect. Otherwise Harbor is off by the difference from that day on: days begin at the wrong time, and so do bills and classes.

What you planned keeps its hour. A class at 18:00 is still at 18:00 after the rules change, and so are closures, requests to rent a room, the time a coach is away and the day sign up opens. Nobody is told, because the hour they know is the same. Classes that another system runs are left to that system. Bills and freezes go by the day, so they do not move. Harbor remembers by which rules each hour was worked out, so it is moved once. That holds also for what you plan with the release before, after an update was taken back: the next newer one puts it right.

**Updates** lists what was put right. A coach who teaches something else at that time comes off the class. It then counts as one that needs a coach, and the list and the calendar say which class the coach has instead. What cannot be moved, because its room is taken, stays where it is, and the list names what is there. Both stand at the top until you change them. Near days are done first, a few classes at a time, so the desk can go on working. With hundreds of clubs the rest is done by the hourly work, in one go. Until then **Updates** names the clubs that are still being put right, and their calendar says so above the classes.

Once an hour Harbor compares the clock of every club in the program and in the database. If they do not agree, the page names them, you get the alarm `zone_rules`, and nothing is billed at those clubs until they do. The front desk and the doors stay open: nobody is refused there because of a day, an hour or a late payment, and the front desk says why. Installing the newest update brings them together again. If there is none, [open an issue](https://github.com/CoderHelm/harbor/issues).

## Failed updates

Harbor keeps running the release it had, and **Updates** says what happened. Alarms go to the email you installed with. Look at the stack's events in the CloudFormation console for the first thing that failed, and [open an issue](https://github.com/CoderHelm/harbor/issues) with it.
