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

## Install from a browser

1. Download `harbor.json` from the [newest release](https://github.com/CoderHelm/harbor/releases). If that page has none, [run Harbor on your machine](try-it.md) instead.
2. Open [CloudFormation](https://console.aws.amazon.com/cloudformation/home#/stacks/create) in the region you want. `us-east-1` is the only one where the firewall can be on. Choose **Upload a template file** and pick `harbor.json`.
3. Name the stack `harbor-prod` and type your email. Everything else has a good answer already.
4. Agree that the stack makes named roles, and create it.
5. When the stack says `CREATE_COMPLETE`, open **Outputs** and follow **Address**. AWS has emailed you a first password. You choose your own and set up an authenticator app, such as the one in your password manager or phone.

## Install from a terminal

You need Node.js 20 or newer and the AWS CLI, version 2.

```sh
npx -y github:CoderHelm/harbor
```

It asks a few questions, shows what it is about to do and waits for a yes. To check the signature of the release first, use this instead. It needs [cosign](https://docs.sigstore.dev/cosign/system_config/installation/) or the [GitHub CLI](https://cli.github.com/):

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
| `AccountInNames` | `off` leaves your AWS account number out of the addresses people see. The installer in the terminal does this by itself. In the console, choose it before you create the stack and never change it later, because that replaces the bucket of files |
| `Hosting` | Leave it at `one`. `many` is for [running Harbor for other organizations](spec/09-hosted-clubs.md). Read [the walls between teams](hosted-doors.md) before you let anybody in. Run `aws iam create-service-linked-role --aws-service-name email.cognito-idp.amazonaws.com` once in the account first |
| `MailFrom` | Only with `Hosting` set to `many`: the address its emails come from. Empty is `no-reply@` and the host name |
| `Demo` | Leave it off. It is for [a public demo](demo.md) and never for a club |
| `AutoUpdate` | `on` lets Harbor update itself in the hour you choose |

More staff are invited in Harbor, under **Settings, Users**. [Signing in](sign-in.md) says how to connect Microsoft, Okta, Google or another directory.

## An address for members

Members sign in to Harbor themselves at an address of their own, apart from the one your staff use. Without a name of yours it is one that AWS gives you.

1. Update the stack with `MembersAddress` on `on`. For an address such as `members.example.com`, give its name as well, before anybody makes a passkey: passkeys work at one address only.
2. In Harbor, open **Settings**, then **Members' sign-in**, and press **Confirm this address**.
3. Tick **Members can sign in**, and save.

Links to pay or to add a card lead to this address from then on. The ones you sent before still work. When you change the address, nobody can sign in until you confirm the new one, and every passkey ends.

## Set up payments

The stack makes an empty secret whose name begins with `harbor-<name>-payments`. Put the provider's keys in it by hand, in AWS Secrets Manager. The update role cannot read it. What to write in it, and how to switch a provider on for a club, is in [Billing](spec/10-billing.md#set-up-a-provider).

Begin with a test account of the provider, and take a payment and give it back. Charge real members only after that.

## Next steps

1. [Connect the way your staff sign in](sign-in.md), and [invite a colleague](staff/invite.md).
2. [Import data](moving-in.md).
3. Set a budget with an alert, as [AWS costs](costs.md#set-a-budget) says.
4. [Restore a backup once](backups.md#test-a-restore), before you rely on it.
