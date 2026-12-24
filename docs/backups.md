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
> Never change `RestoreFromSnapshot` on a running install. It replaces the database.

## Restore to a point in time

Aurora always restores into a new database cluster and leaves the running one alone.

1. In the RDS console, choose the cluster named after your install, such as `harbor-prod`, then **Restore to point in time**.
2. When the new cluster is ready, take a snapshot of it.
3. Install Harbor under a second name with `RestoreFromSnapshot` set to that snapshot.
4. Look at it, and decide which of the two to keep.

## Payments after a restore

A database that was restored to an earlier time does not know what was charged since. So payments are paused: Harbor charges nobody in a billing run, by itself or at the desk, and refunds nothing, until somebody resumes them.

Harbor notices this without your help. Before each payment it keeps a mark in the bucket of files, and it compares the two when it starts, every few minutes and before each payment.

1. Open **Billing**. A line at the top says **Payments are paused**. Open **Payments to check**.
2. Look for each one on the payment provider's own pages, then open it here and enter the result.
3. Sign in again and choose **Resume payments**. Your role needs "Change sign-in, API keys and updates" and "Take payments and send bills" at every club.

From then on this is the only copy that takes payments. An older one that still runs stops by itself when both use the same bucket.

| After | Harbor lists what was asked for since |
| --- | --- |
| A restore beside the same bucket of files | Yes |
| A restore to a time before Harbor kept these marks | Only from the first mark on. The page says so, and you look at the provider for the time before |
| An install under a second name, or one whose bucket was deleted | No. Its files are new, so it only says that you have to look at the provider |

An install that was made from a snapshot before Harbor had this check asks once too.

## What a snapshot leaves out

- **Staff sign-in.** Staff are in Amazon Cognito. After installing from a snapshot, the first admin gets a new first password by email and the others are added again.
- **Files.** Uploaded files are deleted after seven days in any case. The bucket also keeps past events, and it stays when the stack is deleted unless you chose otherwise.

## Test a restore

A backup nobody has restored is a hope. Before you rely on Harbor, install a second copy from a snapshot, sign in, look at a few members, and delete it again.
