---
menu: Protect your AWS account
description: What Harbor sets up by itself, and what only you can switch on in the account around it.
order: 3
also: security mfa root cloudtrail guardduty security hub budget access administrator logs protect
---

# Protect your AWS account

Harbor sets up its own protection. The account around it is yours, and whoever may administer it can read and delete everything in it. These steps keep that circle small and tell you when something is off.

## What the install does by itself

You do not have to switch any of this on.

| Part | What is set |
| --- | --- |
| Database | Encrypted, with no public address. [Backed up all the time](../backups.md), for 35 days. AWS refuses to delete it by itself |
| Files | Private and encrypted, over HTTPS only. Signed papers cannot be changed or deleted before their day |
| Functions | Each has its own role for its own job, and one limit holds for all of them |
| Firewall, in `us-east-1` | A limit for each address, addresses AWS knows as bad, and known attacks |
| Logs | Kept for 90 days, without names, emails or phone numbers |
| Alarms | An email when [something needs a person](../alarms.md) |
| Updates | Only a release that Harbor's own workflow signed, and never one that would replace your data |

[Security and privacy](../spec/07-security.md) has the details.

## Protect the account

1. **Give Harbor an account of its own.** Then nobody who works on something else can reach it, and the bill is easy to read. [AWS Organizations](https://docs.aws.amazon.com/organizations/latest/userguide/orgs_manage_accounts_create.html) makes one in some minutes.
2. **Lock the root user away.** Add [a second factor](https://docs.aws.amazon.com/IAM/latest/UserGuide/enable-mfa-for-root.html), make no access keys for it, and [use an email address that several people read](https://docs.aws.amazon.com/IAM/latest/UserGuide/root-user-best-practices.html). Use it only for what nothing else can do.
3. **Let few people in, each with a sign-in of their own.** With [IAM Identity Center](https://docs.aws.amazon.com/singlesignon/latest/userguide/what-is.html) they use your company directory, get access for some hours at a time, and lose it when they leave. Staff who only use Harbor need no access to AWS.
4. **Keep a record of who did what in AWS.** AWS keeps [90 days of changes](https://docs.aws.amazon.com/awscloudtrail/latest/userguide/view-cloudtrail-events.html) for each region without any setup. To keep it longer, [make a trail](https://docs.aws.amazon.com/awscloudtrail/latest/userguide/cloudtrail-create-a-trail-using-the-console-first-time.html), if you can with its bucket in another account.
5. **Let AWS watch for strange behavior.** Switch on [GuardDuty](https://docs.aws.amazon.com/guardduty/latest/ug/guardduty_settingup.html) in the region of your install and in `us-east-1`. It looks for stolen credentials and unusual access. AWS charges for it by how much it reads, and the first 30 days are free.
6. **Have the settings checked.** [Security Hub](https://docs.aws.amazon.com/securityhub/latest/userguide/what-is-securityhub.html) compares the account with a list of good practice and shows what differs. AWS charges for it as well.
7. **Hear about an unusual bill.** Set [a budget](https://docs.aws.amazon.com/cost-management/latest/userguide/budgets-create.html) a little above [what your install costs](../costs.md). A sudden rise is often the first sign that something is wrong.

Do these once a year too: look at who can still sign in to the account, and [restore a backup](../backups.md#test-a-restore) to see that it works.

## When something looks wrong

1. Look in Harbor under **Activity** for who changed what, and in CloudTrail under **Event history** for changes in AWS.
2. Open the person under **Settings**, **Staff** and turn their access off. That ends every session they have. Take away their access to AWS as well.
3. Turn off keys that others may know under **Settings**, **API keys**. Change the keys of your payment provider at the provider, then in Harbor.
4. Leave the logs and the database as they are, so that you can find out what happened.

If you found a fault in Harbor itself, [report it privately](https://github.com/CoderHelm/harbor/security/advisories/new).
