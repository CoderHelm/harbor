---
who: Whoever may change updates, such as Administrator
also: upgrade release version new patch rollback automatic
---

# Updating

One press puts the newest release in your account, and it is taken back by itself if requests start to fail.

Before you press it for the first time, [make a snapshot of the database](backups.md).

Harbor looks for a release every hour and shows it under **Settings**, **Updates**, where one press starts it. An update prepares a CloudFormation change set, refuses it if it would replace or remove your database, your files or the list of staff, applies it, and watches for ten minutes. If requests start to fail, AWS takes the whole update back. Database changes always work with the release before, so going back is safe.

## Prices that were planned before

If a price change was planned before your club began to send messages about prices, Harbor writes to nobody about it by itself. **Messages** says how many of these messages wait for you, and they go only after somebody presses **Send them**.

## By itself

Set `AutoUpdate` to `on` and Harbor updates itself in the hour you choose with `UpdateDay`, `UpdateHour` and `UpdateTimezone`. A release that was taken back once is not tried again by itself.

## From a terminal

```sh
npx -y github:CoderHelm/harbor update
```

It says how many things will change and waits for a yes. Harbor only moves forward: an older release is refused.

## With your own pipeline

If you deploy Harbor with a pipeline of your own, fill in `RolesBoundary` with a policy that limits every role in the stack. Harbor then has no role to update itself with, and leaves it to the pipeline. The one this project uses is in [Deploying from GitHub](running/from-github.md).

## When a release needs more permission

The update role cannot give itself more permission. If a release needs more, its notes say so, and an administrator applies it once by updating the stack in the CloudFormation console with a role of their own.

## If an update is taken back

Harbor keeps running the release it had, and **Updates** says what happened. Alarms go to the email you installed with. Look at the stack's events in the CloudFormation console for the first thing that failed, and [open an issue](https://github.com/CoderHelm/harbor/issues) with it.
