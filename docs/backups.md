---
also: restore snapshot recover disaster lost point in time
---

# Back up and restore

Backups need no setup. AWS backs up the database continuously, and one copy is kept when you delete Harbor. This page explains how to restore it.

| Copy | Made | Kept |
| --- | --- | --- |
| Continuous backup of the database | By Aurora, all the time | 35 days |
| Last snapshot | When the stack is deleted | Until you delete it |
| Your own snapshot | When you take one in the RDS console | Until you delete it |
| [An export](taking-data-out.md) | When you ask | The zip for one day in Harbor. Once downloaded, as long as you like |

Within the 35 days, Aurora can go back to [any moment](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/Aurora.Managing.Backups.html), not only to a nightly copy.

## Restore from a snapshot

Install again with `RestoreFromSnapshot` set to the name of the snapshot. In the browser it is under **Database** when you create the stack. Harbor starts with everything the snapshot contained.

> [!WARNING]
> `RestoreFromSnapshot` is for a new install. An update that changes it on a running install is rejected, because it would replace the database.

## Restore to a point in time

Aurora always restores into a new database cluster and doesn't touch the running one.

1. In the RDS console, choose the cluster named after your install, such as `harbor-prod`, then **Restore to point in time**.
2. When the new cluster is ready, take a snapshot of it.
3. Install Harbor under a second name with `RestoreFromSnapshot` set to that snapshot.
4. Check it, and decide which of the two to keep.

## What a snapshot leaves out

- **Staff sign-in.** Staff are in Amazon Cognito. After installing from a snapshot, the first administrator gets a new temporary password by email, and you have to invite the others again.
- **Files.** Files uploaded for a move are deleted after seven days in any case. The bucket also keeps past events, and it stays when the stack is deleted unless you chose otherwise.

## Billing after a restore

A restored database doesn't know which payments and refunds were made after the backup. Harbor notices a restore when the database came from another install, or when a billing run, a payment or a refund is missing that it asked for. It then pauses automatic charges at every club and sends an alarm, so nobody is charged or refunded twice.

| While automatic charges are paused | |
| --- | --- |
| Billing runs, retries, installments and late fees | Wait |
| Members paying online | Are told that the club can't take payments at the moment and that nothing was charged |
| Staff taking a payment | See the last payment Harbor knows of, and can take it after asking the payer |
| Staff refunding a payment | Are told that an earlier refund may be missing, and can refund it after checking |
| Returns at the desk | Say that the sale may already have been returned, and go through the second time |
| API keys | Can't take or refund payments |
| Answers from the payment provider | Are still recorded |

Harbor then finds out which payments and refunds were made since the backup. Each one it asks for is also written to the files bucket, where a database restore doesn't undo it, and kept there for 40 days. What happens next depends on the provider:

| Provider | |
| --- | --- |
| Stripe | Harbor reads Stripe's own lists of payments and refunds, from at least a day before the newest payment in the restored database, and records them again. For a refund somebody made at Stripe itself, a person says whether it also comes off the bill |
| Adyen | Adyen has no way to look up a payment or a refund by Harbor's reference. Somebody looks it up in the Customer Area |

To resume:

1. Open **Billing**. The notice at the top says how far Harbor is. If a file can't be read or the provider doesn't answer, it says so, and Harbor tries again by itself.
2. Open the payments and refunds that have no answer yet. Look each one up at the provider by its reference and say what became of it. You can also do this after you resume.
3. If you use Adyen, compare the disputes that arrived there since the backup. Harbor can't ask Adyen for them, so you confirm each account when you resume, and your name is kept in **Activity**. Harbor reads Stripe's disputes itself.
4. Choose **Resume**. An administrator who has just signed in can do this, or somebody whose role may change settings and take payments at every club. Automatic billing and open billing runs continue where they were.

Until a payment or refund has an answer, Harbor charges that payer nothing by itself, and they can't pay online. Staff who refund a payment see whether an earlier refund of it has no answer yet. Everybody else is charged as usual.

If you restored from a snapshot into a new install, the files of the old one are not there. At Adyen, and for the time before you updated to a version that keeps these files, compare the payments and refunds of the time the notice names yourself, and confirm that when you resume. Once you resume, Harbor charges everybody whose payment isn't recorded by then, even if they have paid. Payments by cash, check or wire that staff recorded after the backup are gone as well. Record them again.

When someone pays on a payment page that was opened before the restore, Harbor records the payment as soon as the provider reports it. After installing under a new address, give the provider that address so its reports arrive. See [Stripe](payments/stripe.md) or [Adyen](payments/adyen.md).

### On your own server

If you run `harbor serve` yourself and restore the database and the files folder together, Harbor can't notice the restore. Before you start it again, tell it:

```sh
harbor restored
```

To let Harbor notice a database from another server by itself, set `HARBOR_INSTALL_ID` to a value that differs on every server and never changes on one.

## Test a restore

Test your backup before you rely on Harbor. Install a second copy from a snapshot, sign in, check a few members, and delete the copy again.
