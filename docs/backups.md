---
also: restore snapshot recover disaster lost point in time
---

# Backups and restoring

You have nothing to switch on. AWS backs the database up all the time, and one copy is kept when you delete Harbor. This page says how to get it back.

| Copy | Made | Kept |
| --- | --- | --- |
| Continuous backup of the database | By Aurora, all the time | 35 days |
| Last snapshot | When the stack is deleted | Until you delete it |
| A snapshot of your own | When you take one in the RDS console | Until you delete it |
| [An export](taking-data-out.md) | When you ask | The zip for a day in Harbor, and as long as you like once downloaded |

Within the 35 days, Aurora can go back to [any moment](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/Aurora.Managing.Backups.html), not only to a nightly copy.

## Starting from a snapshot

Install again with `RestoreFromSnapshot` set to the name of the snapshot. In the browser it is under **Database** when you create the stack. Harbor comes up with everything the snapshot held.

> [!WARNING]
> Never change `RestoreFromSnapshot` on a running install. It replaces the database.

## Going back to a moment

Aurora always restores into a new database cluster and leaves the running one alone.

1. In the RDS console, choose the cluster named after your install, such as `harbor-prod`, then **Restore to point in time**.
2. When the new cluster is ready, take a snapshot of it.
3. Install Harbor under a second name with `RestoreFromSnapshot` set to that snapshot.
4. Look at it, and decide which of the two to keep.

## What is not in a snapshot

- **Staff sign-in.** Staff are in Amazon Cognito. After installing from a snapshot, the first admin gets a new first password by email and the others are added again.
- **Files.** Files uploaded for a move are deleted after seven days in any case. The bucket also keeps past events, and it stays when the stack is deleted unless you chose otherwise.

## Rehearse it

A backup nobody has restored is a hope. Before you rely on Harbor, install a second copy from a snapshot, sign in, look at a few members, and delete it again.
