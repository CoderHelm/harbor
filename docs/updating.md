---
who: Whoever may change updates, such as Administrator
also: upgrade release version new patch rollback automatic
---

# Update Harbor

One press installs the newest release in your account. If requests start to fail, the update is taken back by itself.

Before you press it for the first time, [make a snapshot of the database](backups.md).

Harbor looks for a release every hour and shows it under **Settings**, **Updates**, where you can start it. The page also says on which day the newest release was signed. Harbor first checks that its own release workflow signed the release. Then it prepares a CloudFormation change set, and stops if that would replace or remove your database, your files, your staff accounts or the keys of your payment providers. After the update, it watches for ten minutes. If requests start to fail, AWS undoes the whole update. Database changes always work with the previous release, so going back is safe.

Harbor keeps running while it updates. Sometimes a release changes the database settings, and the database restarts. The page says so above the button, and how long Harbor won't respond.

## Prices that were planned before

If a price change was planned before your club began to send messages about prices, Harbor writes to nobody about it by itself. **Messages** says how many of these messages wait for you, and they go only after somebody presses **Send them**.

## What a club sees after the update that moves payments

- Payments that failed or were disputed before the update are read by the rules that hold now. A card that was reported stolen, an account that was closed and a permission that was taken back are not charged again, and the payer is asked for another way to pay.
- Some payers stand under **Billing**, **Billing runs**, **Needs attention**, until a person has looked: those with an open or lost dispute, with a bank debit that came back, or with a payment that failed for a reason Harbor does not know. Each says why. Whoever has looked allows the charge or asks for another way to pay.
- A card that worked again since then goes on as before. Nothing is charged twice, also not on the day of the update.
- A club whose members or cards were brought over from another system, and that Harbor has never billed, counts as charged by that system. Every billing page says so. Harbor charges nobody there until somebody [confirms the switch](moving/10-switch.md). A club that Harbor bills already changes nothing.

## What changes for roles after the update that parts one member from the whole club

Roles and API keys that could only see members or memberships no longer see balances, lists of who owes, price increases, or the list of every planned change. Changing a company now takes the right to change memberships as well. Roles that could see billing keep all of it, and **Settings**, **Roles** asks once whether some of them, such as Front desk, still need it. Reports have a permission of their own, **See reports about whole clubs**. Roles that could see billing have it. Schedule manager is asked about once, and any other role gets it only from you.

**If a program of yours reads payments,** look at three fields. What a caller gets depends on their permissions at the club of the payment:

- `provider` of a stored way to pay can be `null`. It has a name only with `billing.read` or `billing.write`.
- `look` of a payment has short words for the front desk, unless the caller has `billing.write`. They say what happened and whether the member may pay another way now. This goes for a key with only `billing.read` too, so do not compare these words with fixed text.
- `to_do` of a payment is there only with `billing.write`.

## What waits during the update that reads payout reports payout by payout

The update makes an index over the lines of all payouts. For five million lines that takes about ten seconds. A payout report that arrives meanwhile waits and is booked afterwards. Everybody can go on looking at payouts.

## Months that nobody was billed for

After the update, **Billing runs** also names months that lie between two bills of a member and are on neither. Bill each of them, or decide not to, under **Months not billed**. Nobody is billed for them by the update or by a run.

## Automatic updates

Set `AutoUpdate` to `on` and Harbor updates itself in the hour you choose with `UpdateDay`, `UpdateHour` and `UpdateTimezone`. Updates start in this hour, and so do database restarts, so choose an hour when the clubs are closed. If a release was undone once, Harbor doesn't try it again automatically.

There's one exception. Some releases bring a new key for checking signatures, and Harbor can't install a newer one without it. If AWS undoes such a release, Harbor waits three days before it tries again. After three tries it stops, sends an alarm, and waits until you press **Update**. **Updates** says so.

## Update from a terminal

```sh
npx -y github:CoderHelm/harbor update
```

It says how many things will change and waits for a yes. Harbor only moves forward: an older release is refused.

## Update with your own pipeline

If you deploy Harbor with a pipeline of your own, fill in `RolesBoundary` with a policy that limits every role in the stack. Harbor then has no role to update itself with, and leaves it to the pipeline. The one this project uses is in [Deploying from GitHub](running/from-github.md).

## Releases that need more permission

Harbor can't give itself more permissions. If a release needs more, Harbor changes nothing, and **Updates** asks for an AWS administrator to install that release once. Automatic updates also wait, and continue with the next release.

1. In AWS, sign in as an administrator.
2. Download `harbor.json` of the new version from the [releases](https://github.com/CoderHelm/harbor/releases).
3. Open the stack `harbor-<name>` in [CloudFormation](https://console.aws.amazon.com/cloudformation/home) and choose **Update**, **Replace existing template**, **Upload a template file**.
4. Leave the parameters as they are, and leave **Permissions** empty. AWS then uses your own permissions. If you choose a role, the stack keeps it forever, and Harbor can't update itself any more.
5. Tick the box about IAM, and press **Submit**.

Follow the same steps if **Updates** says that a release takes too long. Harbor only installs a release itself if its slow steps take 25 minutes or less.

## Harbor can't check the newest release

If **Updates** says that a signature isn't the one of Harbor's releases, Harbor changed nothing and tries again every hour. If it still says so after a day, sign in to AWS in a terminal as an administrator and update once from there:

```sh
npx -y github:CoderHelm/harbor update
```

This uses the newest installer. If it refuses the signature too, don't install the release, and [open an issue](https://github.com/CoderHelm/harbor/issues).

## Time zones

Countries change their clocks, sometimes with a few weeks' notice. Harbor carries the rules of every time zone with it, so new ones come with an ordinary update, and **Settings**, **Updates** shows which release of them it goes by. The program and the database use the same ones, whatever your database server knows. If an update is taken back, the newer rules stay.

Until an install is updated, both go on with the rules they have. If your country announces a change, install the newest release before the day it takes effect. Otherwise Harbor is off by the difference from that day on: days begin at the wrong time, and so do bills and classes.

What you planned keeps its hour. A class at 18:00 is still at 18:00 after the rules change, and so are closures, requests to rent a room, the time a coach is away and the day sign up opens. Nobody is told, because the hour they know is the same. Classes that another system runs are left to that system. Bills and freezes go by the day, so they do not move. Harbor remembers by which rules each hour was worked out, so it is moved once. That holds also for what you plan with the release before, after an update was taken back: the next newer one puts it right.

**Updates** lists what was put right. A coach who teaches something else at that time comes off the class. It then counts as one that needs a coach, and the list and the calendar say which class the coach has instead. What cannot be moved, because its room is taken, stays where it is, and the list names what is there. Both stand at the top until you change them. Near days are done first, a few classes at a time, so the desk can go on working. With hundreds of clubs the rest is done by the hourly work, in one go. Until then **Updates** names the clubs that are still being put right, and their calendar says so above the classes.

Once an hour Harbor compares the clock of every club in the program and in the database. If they do not agree, the page names them, you get the alarm `zone_rules`, and nothing is billed at those clubs until they do. The front desk and the doors stay open: nobody is refused there because of a day, an hour or a late payment, and the front desk says why. Installing the newest update brings them together again. If there is none, [open an issue](https://github.com/CoderHelm/harbor/issues).

## Failed updates

Harbor keeps running the release it had, and **Updates** says what happened. Alarms go to the email you installed with. Look at the stack's events in the CloudFormation console for the first thing that failed, and [open an issue](https://github.com/CoderHelm/harbor/issues) with it.

### The stack says UPDATE_ROLLBACK_FAILED

AWS couldn't undo the update completely. Harbor keeps running and you get the alarm `update_stuck`, but you can't update until you do this:

1. In AWS, sign in as an administrator and open the stack in [CloudFormation](https://console.aws.amazon.com/cloudformation/home).
2. Choose **Stack actions**, **Continue update rollback**, and don't skip anything. AWS then uses your own permissions.
3. Wait until the stack says **UPDATE_ROLLBACK_COMPLETE**. Then start the update again.

If it stops again, look under **Events** for the part with **UPDATE_FAILED** and [open an issue](https://github.com/CoderHelm/harbor/issues) before you skip anything.
