---
menu: Protect your AWS account
description: What Harbor sets up for you, and what you can turn on in your AWS account.
order: 3
also: security mfa root cloudtrail guardduty security hub budget access administrator logs protect
---

# Protect your AWS account

Harbor sets up its own protection. The AWS account is yours, and its administrators can read and delete everything in it. These steps help you keep that group small and notice when something is wrong.

## What Harbor sets up

You don't need to turn any of this on. Only the alarms need you once: press the link in the first email from AWS, or they can't reach you.

| Part | Protection |
| --- | --- |
| Database | Encrypted, with no public address. [Backed up all the time](../backups.md), for 35 days. Protected from being deleted on its own |
| Files | Private and encrypted, over HTTPS only. Harbor can't change signed papers, or delete them before their time is up |
| Functions | Each one can only do its own job, and one limit applies to all of them |
| Firewall | A limit for each address, addresses AWS knows as bad, and known attacks |
| Logs | Kept for 90 days, without names, emails or phone numbers. If the database rejects a row, its log names the rule, not what was in the row |
| Alarms | An email when [something needs your attention](../alarms.md) |
| Updates | Only releases signed by Harbor's own workflow, and never one that would replace your data |

[Security and privacy](../spec/07-security.md) has the details.

## Protect the account

1. **Give Harbor an account of its own.** People who work on other things then can't reach it, and the bill is easy to read. [AWS Organizations](https://docs.aws.amazon.com/organizations/latest/userguide/orgs_manage_accounts_create.html) creates one in a few minutes.
2. **Lock the root user away.** Add [a second factor](https://docs.aws.amazon.com/IAM/latest/UserGuide/enable-mfa-for-root.html), don't create access keys for it, and [use an email address that several people read](https://docs.aws.amazon.com/IAM/latest/UserGuide/root-user-best-practices.html). Only use it for tasks that need it.
3. **Give access to few people, each with their own sign-in.** With [IAM Identity Center](https://docs.aws.amazon.com/singlesignon/latest/userguide/what-is.html) they use your company directory, get access for a few hours at a time, and lose it when they leave. Staff who only use Harbor don't need access to AWS.
4. **Keep a record of who did what in AWS.** AWS keeps [90 days of changes](https://docs.aws.amazon.com/awscloudtrail/latest/userguide/view-cloudtrail-events.html) for each region without any setup. To keep it longer, [make a trail](https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-create-a-trail-using-the-console-first-time.html), if possible with its bucket in another account.
5. **Let AWS watch for strange behavior.** Turn on [GuardDuty](https://docs.aws.amazon.com/guardduty/latest/ug/guardduty_settingup.html) in the region of your install and in `us-east-1`. It looks for stolen credentials and unusual access. The price depends on how much it reads, and the first 30 days are free.
6. **Have the settings checked.** [Security Hub CSPM](https://docs.aws.amazon.com/securityhub/latest/userguide/what-is-securityhub.html) compares your account with a list of best practices and shows what is different. AWS charges for this too.
7. **Get notified about an unusual bill.** Set [a budget](https://docs.aws.amazon.com/cost-management/latest/userguide/budgets-create.html) a little above [what you pay in a normal month](../costs.md#set-a-budget). A sudden rise is often the first sign that something is wrong.

Once a year, check who can still sign in to the account, and [restore a backup](../backups.md#test-a-restore) to make sure it works.

## When something looks wrong

1. See who changed what in Harbor under **Settings**, **Activity**, and in AWS under **CloudTrail**, **Event history**.
2. Open the person under **Settings**, **Staff** and turn their access off. This signs them out everywhere. Remove their access to AWS too.
3. If someone else may know an API key, turn it off under **Settings**, **API keys**. Make new keys for your payment provider at the provider, then put them in the secret whose name begins with `harbor-<name>-payments` in AWS Secrets Manager. [What to write in it](../spec/10-billing.md#set-up-a-provider).
4. Keep the logs and the database as they are, so you can find out what happened.

If you found a security problem in Harbor itself, [report it privately](https://github.com/CoderHelm/harbor/security/advisories/new).
