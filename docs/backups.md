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

A restored database doesn't know which payments were made after the backup. Harbor notices a restore when the database came from another install, or when a billing run or a payment is missing that it asked for. It then pauses automatic charges at every club and sends an alarm, so nobody is charged twice.

| While automatic charges are paused | |
| --- | --- |
| Billing runs, retries, installments and late fees | Wait |
| Members paying online | Are told that the club can't take payments at the moment and that nothing was charged |
| Staff taking a payment | See the last payment Harbor knows of, and can take it after asking the payer. This includes the first payment after the restore |
| Refunds by staff | Work |
| API keys | Can't take payments |
| Answers from the payment provider | Are still recorded |

To resume:

1. Open **Billing**. The notice at the top gives the time of the newest payment in the restored database.
2. At your payment provider, look up the payments from that time until now.
3. Record the ones that are missing in Harbor. Harbor does not ask the provider for them, and would charge them again.
4. Choose **Resume**. An administrator who has just signed in can do this, or somebody whose role may change settings and take payments at every club. Automatic billing and open billing runs continue where they were.

When someone pays on a payment page that was opened before the restore, Harbor records the payment as soon as the provider reports it. After installing under a new address, give the provider that address so its reports arrive. See [Stripe](payments/stripe.md) or [Adyen](payments/adyen.md).

### On your own server

If you run `harbor serve` yourself, run this after every restore, before you start Harbor again:

```sh
harbor restored
```

It pauses automatic charges until somebody resumes them as above.

Harbor also keeps a mark in its files folder and the same one in the database. When they differ, or the folder is empty, it pauses automatic charges by itself. So keep that folder when the server restarts. In a container, put it on a volume. `HARBOR_FILES` says [where it is](commands.md#settings).

To let Harbor notice a database from another server too, set `HARBOR_INSTALL_ID` to a value that differs on every server and never changes on one.

## Test a restore

Test your backup before you rely on Harbor. Install a second copy from a snapshot, sign in, check a few members, and delete the copy again.
