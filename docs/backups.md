---
also: restore snapshot recover disaster lost point in time
---

# Back up and restore

Backups need no setup. AWS backs the database up all the time, and one copy is kept when you delete Harbor. This page says how to restore it.

| Copy | Made | Kept |
| --- | --- | --- |
| Continuous backup of the database | By Aurora, all the time | 35 days |
| Last snapshot | When the stack is deleted | Until you delete it |
| A snapshot of your own | When you take one in the RDS console | Until you delete it |
| [An export](taking-data-out.md) | When you ask | The zip for a day in Harbor, and as long as you like once downloaded |

Within the 35 days, Aurora can go back to [any moment](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/Aurora.Managing.Backups.html), not only to a nightly copy.

## Restore from a snapshot

Install again with `RestoreFromSnapshot` set to the name of the snapshot. In the browser it is under **Database** when you create the stack. Harbor comes up with everything the snapshot held.

> [!WARNING]
> `RestoreFromSnapshot` is for a new install. An update that changes it on a running one is refused, because it would replace the database.

## Restore to a point in time

Aurora always restores into a new database cluster and leaves the running one alone.

1. In the RDS console, choose the cluster named after your install, such as `harbor-prod`, then **Restore to point in time**.
2. When the new cluster is ready, take a snapshot of it.
3. Install Harbor under a second name with `RestoreFromSnapshot` set to that snapshot.
4. Look at it, and decide which of the two to keep.

## What a snapshot leaves out

- **Staff sign-in.** Staff are in Amazon Cognito. After installing from a snapshot, the first admin gets a new first password by email and the others are added again.
- **Files.** Files uploaded for a move are deleted after seven days in any case. The bucket also keeps past events, and it stays when the stack is deleted unless you chose otherwise.

## Billing after a restore

When Harbor has billed since the moment the backup is from, its billing runs pause, so that nobody is charged a second time. Compare the payments with your payment provider, and then let the billing go on under **Billing runs**.

## Test a restore

A backup nobody has restored is a hope. Before you rely on Harbor, install a second copy from a snapshot, sign in, look at a few members, and delete it again.
