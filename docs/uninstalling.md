---
also: delete remove stop leave aws
---

# Uninstall Harbor

These steps remove Harbor from your AWS account. A last copy of the database is kept, so you can still change your mind.

1. [Take a copy of everything](taking-data-out.md) first if you are moving on.
2. Delete the stack, in the CloudFormation console or from a terminal:

   ```sh
   npx -y github:CoderHelm/harbor uninstall
   ```

The command asks you to type the name of the install, and does so even with `--yes`.

The database is protected, so it can't be deleted on its own in the RDS console. When you delete the stack, that protection is turned off first. If AWS still says `Cannot delete protected Cluster`, open the cluster in the [RDS console](https://console.aws.amazon.com/rds/home), choose **Modify**, turn **Deletion protection** off with **Apply immediately**, and delete the stack again.

## What is kept

- **A last snapshot of the database is always kept.**
- **The files are kept too**, unless `KeepFilesOnDelete` is `false`. Then Harbor deletes them and their bucket while the stack is deleted. CloudFormation says **DELETE_SKIPPED** for the bucket all the same, so look in S3 whether `harbor-<name>-files-...` is gone. If there was not enough time for all the files, it is still there. Empty and delete it by hand.
- **Signed papers are always kept**, in a bucket of their own. AWS refuses to empty it before the time each paper has to be kept is over, unless an administrator lifts the lock on purpose.
- Deleting in the console also leaves the update role and its limit, in IAM under the path `/harbor-update/`: a role cannot delete itself. They cost nothing, and `uninstall` removes them.
- Outside `us-east-1`, the firewall can be left behind if AWS doesn't release it in time. It is named `harbor-<name>` in the [AWS WAF console](https://us-east-1.console.aws.amazon.com/wafv2/homev2/web-acls?region=global), under **Global (CloudFront)**, and AWS charges for it until you delete it. `uninstall` says so when it finds it.

AWS charges a little for keeping the snapshot and the files, so delete both by hand when you are sure.

## Restore Harbor

`uninstall` prints the command for this at the end:

```sh
npx -y github:CoderHelm/harbor install --restore <snapshot>
```

In the console, set `RestoreFromSnapshot` to the name of the snapshot instead. Sign-in starts fresh, so staff are invited again. [Back up and restore](backups.md) says what comes back and what does not.
