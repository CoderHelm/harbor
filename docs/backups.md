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

If Harbor has billed since the backup was made, its billing runs are paused so nobody is charged twice. Compare the payments with your payment provider, then resume billing under **Billing runs**.

## Test a restore

Test your backup before you rely on Harbor. Install a second copy from a snapshot, sign in, check a few members, and delete the copy again.
