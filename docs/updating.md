---
who: Whoever may change updates, such as Administrator
also: upgrade release version new patch rollback automatic
---

# Update Harbor

One press installs the newest release in your account. If requests start to fail, the update is taken back by itself.

Before you press it for the first time, [make a snapshot of the database](backups.md).

Harbor looks for a release every hour and shows it under **Settings**, **Updates**, where one press starts it. An update checks that Harbor's release workflow signed the release, prepares a CloudFormation change set, refuses it if it would replace or remove your database, your files or the list of staff, applies it, and watches for ten minutes. If requests start to fail, AWS takes the whole update back. Database changes always work with the release before, so going back is safe.

Harbor keeps running while it updates. Now and then a release changes the settings of the database, which then restarts. The page says so above the button, and how many seconds nobody gets an answer.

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

## Months that nobody was billed for

After the update, **Billing runs** also names months that lie between two bills of a member and are on neither. Bill each of them, or decide not to, under **Months not billed**. Nobody is billed for them by the update or by a run.

## Automatic updates

Set `AutoUpdate` to `on` and Harbor updates itself in the hour you choose with `UpdateDay`, `UpdateHour` and `UpdateTimezone`. The update begins in this hour. A release that restarts the database does so then as well, so choose an hour when the clubs are closed. A release that was taken back once is not tried again by itself.

## Update from a terminal

```sh
npx -y github:CoderHelm/harbor update
```

It says how many things will change and waits for a yes. Harbor only moves forward: an older release is refused.

## Update with your own pipeline

If you deploy Harbor with a pipeline of your own, fill in `RolesBoundary` with a policy that limits every role in the stack. Harbor then has no role to update itself with, and leaves it to the pipeline. The one this project uses is in [Deploying from GitHub](running/from-github.md).

## Releases that need more permission

The update role cannot give itself more permission. If a release needs more, Harbor changes nothing, and **Updates** says that an administrator of AWS has to do it once. Automatic updates wait too, and go on with the release after it.

1. In AWS, sign in as an administrator. Under [IAM, Roles](https://console.aws.amazon.com/iam/home#/roles), use a role that CloudFormation may use and that has administrator rights. To make one, choose **Create role**, **AWS service**, **CloudFormation**, and the policy **AdministratorAccess**.
2. Download `harbor.json` of the new version from the [releases](https://github.com/CoderHelm/harbor/releases).
3. Open the stack `harbor-<name>` in [CloudFormation](https://console.aws.amazon.com/cloudformation/home) and choose **Update**, **Replace existing template**, **Upload a template file**.
4. Leave the parameters as they are. Under **Permissions**, choose the role from step 1. With Harbor's own update role, AWS refuses the update and cannot always put everything back.
5. Tick the box about IAM, and press **Submit**.

From a terminal, one command does steps 2 to 5:

```sh
npx -y github:CoderHelm/harbor update --role arn:aws:iam::<account>:role/<role>
```

If you have never updated from Harbor, leave the role out in both ways. AWS then works with your own sign-in.

The stack keeps the role you chose until Harbor updates itself again. Delete the role only after that: CloudFormation could not change or delete the stack without it.

## Time zones

Countries change their clocks, sometimes with a few weeks' notice. Harbor carries the rules of every time zone with it, so new ones come with an ordinary update, and **Settings**, **Updates** shows which release of them it goes by. The program and the database use the same ones, whatever your database server knows. If an update is taken back, the newer rules stay.

Until an install is updated, both go on with the rules they have. If your country announces a change, install the newest release before the day it takes effect. Otherwise Harbor is off by the difference from that day on: days begin at the wrong time, and so do bills and classes.

Once an hour Harbor compares the clock of every club in the program and in the database. If they do not agree, the page names them, you get the alarm `zone_rules`, and nothing is billed at those clubs until they do. The front desk and the doors stay open: nobody is refused there because of a day, an hour or a late payment, and the front desk says why. Installing the newest update brings them together again. If there is none, [open an issue](https://github.com/CoderHelm/harbor/issues).

## Failed updates

Harbor keeps running the release it had, and **Updates** says what happened. Alarms go to the email you installed with. Look at the stack's events in the CloudFormation console for the first thing that failed, and [open an issue](https://github.com/CoderHelm/harbor/issues) with it.

### The stack says UPDATE_ROLLBACK_FAILED

AWS could not put one part back. Harbor goes on running, but the stack takes no update until this is done:

1. Open the stack in [CloudFormation](https://console.aws.amazon.com/cloudformation/home), then **Events**, and find the lines with **UPDATE_FAILED** that came after **UPDATE_ROLLBACK_IN_PROGRESS**. They name the part.
2. If the part is **DeployRole** or **Boundary**, choose **Stack actions**, **Continue update rollback**. Open the advanced settings, and under **Resources to skip** choose the one that the events name and nothing else. AWS refused to change it, so it still says what it said before and nothing is lost.
3. For any other part, [open an issue](https://github.com/CoderHelm/harbor/issues) before you skip it.
4. Wait until the stack says **UPDATE_ROLLBACK_COMPLETE**. Then start the change again with a role of your own, as [above](#releases-that-need-more-permission).
