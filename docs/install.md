---
menu: Host it yourself on AWS
description: Put Harbor in your own AWS account, from a browser or a terminal, and sign in as its first administrator.
time: 10 to 25 minutes, most of it waiting for the database and the address
needs: An AWS account that you administer, and an email address
also: self host hosting deploy cloudformation setup own server aws
---

# Host Harbor yourself

At the end Harbor runs in your own AWS account, at an address of its own, and you are its first administrator. Harbor is free. You pay AWS for what it uses, see [What it costs](costs.md).

Everything Harbor makes is in one CloudFormation stack, named `harbor-<name>`. Use an account that holds nothing else you need. When you delete the stack, Harbor is gone from the account, and [a last copy of the database is kept](uninstalling.md).

## From your browser

1. Download `harbor.json` from the [newest release](https://github.com/CoderHelm/harbor/releases). If that page has none, [run Harbor on your machine](try-it.md) instead.
2. Open [CloudFormation](https://console.aws.amazon.com/cloudformation/home#/stacks/create) in the region you want. `us-east-1` is the only one where the firewall can be on. Choose **Upload a template file** and pick `harbor.json`.
3. Name the stack `harbor-prod` and type your email. Everything else has a good answer already.
4. Agree that the stack makes named roles, and create it.
5. When the stack says `CREATE_COMPLETE`, open **Outputs** and follow **Address**. AWS has emailed you a first password. You choose your own and set up an authenticator app, such as the one in your password manager or phone.
6. AWS also asks you by email to confirm a subscription to alerts. Choose **Confirm subscription**. Without it you are not told when something in Harbor is stuck.

## From a terminal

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

## Choices

| Parameter | When to change it |
| --- | --- |
| `DatabaseMin` | The database is always awake, at `0.5` or more. `0` is only for trying Harbor out: the database then sleeps after 30 minutes without use, and the first person after that waits 15 seconds or more, also at the door |
| `Standby` | `on` keeps a second copy of the database in another zone. It costs as much again |
| `Hostname`, `HostedZone` | Your own address, when its domain is in Route 53 in the same account. Give the id of the zone, and Harbor makes the certificate and the records itself. In `us-east-1` only |
| `Hostname`, `DomainCertificateArn` | Your own address, when its domain is anywhere else. Make a certificate for it in AWS Certificate Manager in `us-east-1` first, and afterwards point a CNAME record at the output **HostnameTarget** |
| `AccountInNames` | `off` leaves your AWS account number out of the addresses people see. The installer in the terminal does this by itself. In the console, choose it before you create the stack and never change it later, because that replaces the bucket of files |
| `Hosting` | Leave it at `one`. `many` is for [running Harbor for other organizations](spec/09-hosted-clubs.md). Read [the walls between teams](hosted-doors.md) before you let anybody in. Run `aws iam create-service-linked-role --aws-service-name email.cognito-idp.amazonaws.com` once in the account first |
| `MailFrom` | Only with `Hosting` set to `many`: the address its emails come from. Empty is `no-reply@` and the host name |
| `Demo` | Leave it off. It is for [a public demo](demo.md) and never for a club |
| `AutoUpdate` | `on` lets Harbor update itself in the hour you choose |

More staff are invited in Harbor, under **Settings, Users**. [Signing in](sign-in.md) says how to connect Microsoft, Okta, Google or another directory.

## Taking payments

The stack makes an empty secret whose name begins with `harbor-<name>-payments`. Put the provider's keys in it by hand, in AWS Secrets Manager. The update role cannot read it. What to write in it, and how to switch a provider on for a club, is in [Billing](spec/10-billing.md#switching-a-provider-on).

Begin with a test account of the provider, and take a payment and give it back. Charge real members only after that.

## Next

1. [Connect the way your staff sign in](sign-in.md), and [invite a colleague](staff/invite.md).
2. [Bring your data in](moving-in.md).
3. Set a budget with an alert, as [What it costs](costs.md#keep-an-eye-on-it) says.
4. [Restore a backup once](backups.md#rehearse-it), before you rely on it.
