# Install Harbor in your AWS account

> **There is no release yet, and this has not been tried in a real account.** The template is checked on every change. Try it in an account that holds nothing you need, and tell us what happened.

Everything Harbor makes is in one CloudFormation stack in your own account, named `harbor-<name>`. It takes 10 to 25 minutes, most of it waiting for the database and CloudFront. You need to be an administrator of the account.

## From your browser

1. Download `harbor.json` from the [newest release](https://github.com/CoderHelm/harbor/releases/latest).
2. Open [CloudFormation](https://console.aws.amazon.com/cloudformation/home#/stacks/create) in the region you want. `us-east-1` is the only one where the firewall can be on. Choose **Upload a template file** and pick `harbor.json`.
3. Name the stack `harbor-prod` and type your email. Everything else has a good answer already.
4. Agree that the stack makes named roles, and create it.
5. When the stack says `CREATE_COMPLETE`, open **Outputs** and follow **Address**. AWS has emailed you a first password. You choose your own and set up an authenticator app, such as the one in your password manager or phone.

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
| `DatabaseMin` | `0` lets the database sleep. The first page after that takes about 15 seconds. Use `0.5` or more for a club that is open |
| `Standby` | `on` keeps a second copy of the database in another zone. It costs as much again |
| `Hostname`, `HostedZone` | Your own address, when its domain is in Route 53 in the same account. Give the id of the zone, and Harbor makes the certificate and the records itself. In `us-east-1` only |
| `Hostname`, `DomainCertificateArn` | Your own address, when its domain is anywhere else. Make a certificate for it in AWS Certificate Manager in `us-east-1` first, and afterwards point a CNAME record at the output **HostnameTarget** |
| `Demo` | Leave it off. It is for [a public demo](demo.md) and never for a club |
| `AutoUpdate` | `on` lets Harbor update itself in the hour you choose |

More staff are added in the Cognito console for now, in the user pool named after the install.

## Taking payments

> **No payment provider has been tried with a real account yet.** Try it with a test account of the provider first.

The stack makes an empty secret whose name begins with `harbor-<name>-payments`. Put the provider's keys in it by hand, in AWS Secrets Manager. The update role cannot read it. What to write in it, and how to switch a provider on for a club, is in [Billing](spec/10-billing.md#switching-a-provider-on).

## Updating

Harbor looks for a release every hour and shows it under **Updates**, where one press starts it. An update prepares a CloudFormation change set, refuses it if it would replace or remove your database, your files or the list of staff, applies it, and watches for ten minutes. If requests start to fail, AWS takes the whole update back. Database changes always work with the release before, so going back is safe.

The update role cannot give itself more permission. If a release needs more, its notes say so, and an administrator applies it once by updating the stack in the CloudFormation console with a role of their own.

## Removing

Delete the stack, in the console or with `uninstall`. A last snapshot of the database is **always** kept, and so are the files unless `KeepFilesOnDelete` is `false`. Deleting in the console also leaves the update role and its limit, in IAM under the path `/harbor-update/`: a role cannot delete itself. They cost nothing, and `uninstall` removes them.

AWS charges a little for keeping the snapshot and the files, so delete both by hand when you are sure. To come back, run the command `uninstall` printed at the end, `npx -y github:CoderHelm/harbor install --restore <snapshot>`, or set `RestoreFromSnapshot` to the name of the snapshot in the console. Sign-in starts fresh: staff are invited again.

Take a copy first if you are moving on: **Move data**, then **Make a copy**, gives you everything as plain files.
