---
menu: Install on AWS
description: Put Harbor in your own AWS account, from a browser or a terminal, and sign in as its first administrator.
time: 10 to 25 minutes, most of it waiting for the database and the address
needs: An AWS account that you administer, and an email address
also: self host hosting deploy cloudformation setup own server aws
---

# Install on AWS

These steps put Harbor in your own AWS account, at an address of its own, with you as its first administrator. Harbor is free. You pay AWS for what it uses, see [AWS costs](costs.md).

Everything Harbor makes is in one CloudFormation stack, named `harbor-<name>`. Use an account that holds nothing else you need. When you delete the stack, Harbor is gone from the account, and [a last copy of the database is kept](uninstalling.md).

## Before you start

- The AWS account is on the paid plan. The Free plan [does not allow this database](running/when-the-install-stops.md#your-aws-account).
- You can sign in to it as an administrator, and not as the root user.
- If Harbor gets your own address, you know where its domain is managed.

## Install from a browser

1. Open [Install Harbor on AWS](https://harborforclubs.com/install/) and answer the questions: region, address, size, standby copy and updates. Nothing you choose is sent to us.
2. Press **Launch stack**. AWS opens with the template, the name of the stack and every setting filled in.
3. Type your email in **AdminEmail**.
4. Tick **I acknowledge that AWS CloudFormation might create IAM resources with custom names**, and press **Create stack**.
5. Follow the link in the email **AWS Notification - Subscription Confirmation**. Until you do, no alarm reaches you.
6. When the stack says **CREATE_COMPLETE**, open **Outputs** and follow **Address**. Another email, from no-reply@verificationemail.com, has your first password. You choose your own and set up an authenticator app, such as the one in your password manager or phone.
7. If your domain is not in Route 53, add a CNAME record for your address where it is managed. Its value is the output **HostnameTarget**.

![The questions of the install page, with what was chosen and the button Launch stack beside them](images/install-page-wide-light.webp)

If the stack says **ROLLBACK_COMPLETE**, see [When the install stops](running/when-the-install-stops.md).

## Set up Harbor

After your first sign-in, Harbor opens **Set up Harbor**. It has four parts: your AWS account, your people, your club and your front desk. Harbor checks each step against your install while the page is open, says what to do, and shows what you have to copy. A step can be left for later. Until all are done, the top bar shows how many are left, and you find the page under **Settings**, **Set up Harbor**.

![Set up Harbor, with the steps that are done, the one that is open and what it checks](images/set-up-wide-light.webp)

## How staff sign in

Your staff sign in through Amazon Cognito in your own AWS account. The install makes the user pool, and there is nothing to set up. Everyone needs a second step: an authenticator app, which they set up at their first sign-in, or a passkey, which they can add after that.

You can connect Microsoft, Okta, Google or another company directory afterwards. [How sign-in works](sign-in.md#connect-a-directory) has the steps.

## Email

Harbor uses three AWS services for email. The first two work without more setup than one link.

| What | Who sends it | What you do |
| --- | --- | --- |
| Invitations and first passwords for staff | Amazon Cognito, from `no-reply@verificationemail.com` | Nothing. If one is missing, look in the spam folder |
| Alarms | Amazon SNS | Follow the link in **AWS Notification - Subscription Confirmation** |
| Messages to members | Amazon SES, from your own domain | [Set up email to members](messages/email.md). Begin early, because AWS has to approve it |

Cognito sends [at most 50 emails a day for the whole AWS account](https://docs.aws.amazon.com/cognito/latest/developerguide/quotas.html), and counts again from 09:00 UTC. Codes for a forgotten password count too. If you have more staff than that, [set up your own domain](messages/email.md) first. The first invitation to each person then comes from there. Or [connect your company directory](sign-in.md#connect-a-directory) first. People who sign in with the directory need no email from Cognito.

## Check the signature

CloudFormation fetches the template from Amazon S3, at an address that holds the version. A file there is written once and never replaced. To check it before you launch, compare its hash with the one in the release on GitHub, which the release workflow signed. It needs [cosign](https://docs.sigstore.dev/cosign/system_config/installation/).

Write the version you install in the first line.

```sh
V=v1.2.3
S3=https://harborforclubs-releases.s3.us-east-1.amazonaws.com/$V
curl -fsSO $S3/harbor.json -fsSO $S3/SHA256SUMS -fsSO $S3/SHA256SUMS.sigstore.json
cosign verify-blob --bundle SHA256SUMS.sigstore.json \
  --certificate-identity https://github.com/CoderHelm/harbor/.github/workflows/release.yml@refs/tags/$V \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com SHA256SUMS
grep harbor.json SHA256SUMS | shasum -a 256 -c
```

The template holds the hash of the program. The stack compares it while it is made, and stops if the program is another one.

## Install from a terminal

You need Node.js 20 or newer and the AWS CLI, version 2.

```sh
npx -y github:CoderHelm/harbor
```

It asks a few questions, shows what it will do and waits for you to confirm. It only installs releases signed by Harbor's own workflow. To check the installer itself before it runs, use this instead. You need [cosign](https://docs.sigstore.dev/cosign/system_config/installation/) or the [GitHub CLI](https://cli.github.com/):

```sh
curl -fsSL https://github.com/CoderHelm/harbor/releases/latest/download/install.sh | sh
```

| Command | What it does |
| --- | --- |
| `npx -y github:CoderHelm/harbor status` | Where it is, what it runs and whether an alarm is ringing |
| `npx -y github:CoderHelm/harbor update` | Updates to the newest release |
| `npx -y github:CoderHelm/harbor uninstall` | Deletes it, after you type its name |

## Parameters

| Parameter | When to change it |
| --- | --- |
| `DatabaseMin` | The database is always awake, at `0.5` or more. `0` is for a public demo. In an install for a club the regular work [keeps the database awake](costs.md#database), so it saves nothing |
| `RequestsAtOnce` | Leave it at `auto`. Harbor then works out how many requests fit its database and your account, and looks again every day and with every update. AWS keeps this much of your account's [Lambda concurrency](https://docs.aws.amazon.com/lambda/latest/dg/configuration-concurrency.html) for Harbor, and Harbor uses no more. In an account that has too little to spare there is no limit. A number replaces what Harbor worked out, and `0` takes the limit away. The output **Room** of the stack says what holds now |
| `DatabaseMax` | The most the database grows to. How many connections it allows follows from it, and [changes only when the database restarts](https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/aurora-serverless-v2.setting-capacity.html#aurora-serverless-v2.max-connections). The output **Room** says so when a restart is still to come |
| `Standby` | `on` keeps a second copy of the database in another zone. It costs as much again |
| `Hostname`, `HostedZone` | Your own address, when its domain is in Route 53 in the same account. Give the id of the zone, and Harbor makes the certificate and the records itself. In `us-east-1` only |
| `Hostname`, `DomainCertificateArn` | Your own address, when its domain is anywhere else. Make a certificate for it in AWS Certificate Manager in `us-east-1` first, and afterwards point a CNAME record at the output **HostnameTarget** |
| `AccountInNames` | `off` leaves your AWS account number out of the addresses people see. The [install page](https://harborforclubs.com/install/) and the installer in the terminal choose this for you. If you make the stack in the console yourself, choose it before you create the stack. [It cannot be changed later](#change-a-setting-later) |
| `Hosting` | Leave it at `one`. `many` is for [running Harbor for other organizations](spec/09-hosted-clubs.md). Read [the walls between teams](hosted-doors.md) before you let anybody in. It cannot be changed later. Run `aws iam create-service-linked-role --aws-service-name email.cognito-idp.amazonaws.com` once in the account first |
| `MailFrom` | Only with `Hosting` set to `many`: the address its emails come from. Empty is `no-reply@` and the host name |
| `Demo` | Leave it off. It is for [a public demo](demo.md) and never for a club |
| `AutoUpdate` | `on` lets Harbor update itself in the hour you choose |

More staff are invited in Harbor, under **Settings, Staff**. [Signing in](sign-in.md) says how to connect Microsoft, Okta, Google or another directory.

## Change a setting later

What you answered on the install page is kept with the stack, and most of it can be changed while Harbor runs.

1. Open the stack `harbor-<name>` in [CloudFormation](https://console.aws.amazon.com/cloudformation/home), in the region Harbor is in, and choose **Update**.
2. Choose **Use existing template**, so that you change a setting and not the version of Harbor.
3. Under the parameters, change the value and leave the others as they are.
4. Tick the box about IAM, and press **Update stack**.

AWS changes only what belongs to that setting. If a step fails, it puts back what was there and the stack says **UPDATE_ROLLBACK_COMPLETE**. Until the stack is done, Harbor starts no update of its own.

| To change | Parameter |
| --- | --- |
| The address | `Hostname` with `HostedZone` or `DomainCertificateArn`. Read [the next part](#give-harbor-a-new-address) first |
| The size of the database | `DatabaseMin` and `DatabaseMax` |
| The standby copy | `Standby` |
| When Harbor updates itself | `AutoUpdate`, `UpdateDay`, `UpdateHour` and `UpdateTimezone` |
| The firewall | `Firewall` |
| Who gets the alarms | `AdminEmail`. The new address gets an email from AWS and has to confirm it. It also gets a first password. The first administrator still signs in as before, and only somebody who is invited under **Settings, Staff** gets rights in Harbor. If nobody has signed in yet, the new address becomes the first administrator. If the address already has a password account, AWS refuses it here, so [add it to the alarms](alarms.md) instead |

These stay as they were on the first day:

- the region
- the install name, `Stage`
- `AccountInNames`, `Hosting` and `RestoreFromSnapshot`

A different value would mean a new, empty database or a new bucket. AWS stops such an update before it changes the database or a bucket, and puts the stack back as it was. If you changed `Stage`, the reason is **Modifying service token is not allowed**. A policy with the new name can stay in IAM under the path `/harbor-update/`. It isn't used and costs nothing, and you can delete it. To use another name, [install Harbor again from a snapshot](backups.md#restore-from-a-snapshot). That page also says what a snapshot leaves out.

### Give Harbor a new address

AWS makes this change with your own permissions, so sign in as an administrator. Leave **Permissions** empty. If your domain is not in Route 53, add its CNAME record afterwards, as in the [install](#install-from-a-browser).

- **Staff** open the new address, sign in there once more and save it as their bookmark. Passwords, authenticator apps and passkeys go on working, because they belong to the sign-in page at AWS and that one keeps its address.
- **The address before** ends if it was your own. The one from AWS that ends in `cloudfront.net` still opens Harbor, but staff can sign in only at the new address.
- **A company directory** sends people back to the new address. Give it `https://<new address>/sign-in` as a further return address before you change the stack.
- **A payment provider** sends its notices to the address you gave it. Copy the new one from **Send notices to** in the billing settings of each club.
- **Messages** go on with the address that was set. Change **Harbor's own address** under **Members**, **Messages**, **Setup**, in **Where buttons lead**.
- **Machines** with `harbor-desk` are [paired again](running/scanners-and-doors.md#pair-a-machine) with the new address, and so are your own programs that call the API.

## Set up payments

The stack makes an empty secret whose name begins with `harbor-<name>-payments`. Put the provider's keys in it by hand, in AWS Secrets Manager. The update role cannot read it. What to write in it, and how to switch a provider on for a club, is in [Billing](spec/10-billing.md#set-up-a-provider).

Begin with a test account of the provider, and take a payment and give it back. Charge real members only after that.

## Next steps

1. Set a budget with an alert, as [AWS costs](costs.md#set-a-budget) says.
2. [Restore a backup once](backups.md#test-a-restore), before you rely on it.
